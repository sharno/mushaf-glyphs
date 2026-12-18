//! Refits contours as smooth quadratic chains in TrueType's cheapest form:
//! off-curve points whose on-curve joins are their implied midpoints, so the
//! curve is tangent-continuous and each curve costs one stored point. Only
//! corners of the original become explicit on-curve points.
//!
//! The fit works on the original outline in display pixels with a tolerance
//! taken from the local stroke width, so thin strokes are held tighter. The
//! result is integer points on a pixel grid, exactly what the archive keeps.

use crate::grid::{self, Grid, GridPt, Stored, StoredContour};
use crate::judge::{Limits, Report, Reference, Spot, Topology};
use crate::outline::{Contour, Kind, Outline, Pt};

/// Resampling step along the original outline, px.
const SPACING: f32 = 0.25;
/// Corner test: turn between the chords this far back and ahead, px.
const CORNER_REACH: f32 = 1.5;
const CORNER_ANGLE: f32 = 35. * std::f32::consts::PI / 180.;

/// A span becomes a straight line only if the original stays this close to
/// the chord, well under the judge's 0.3 px bend limit.
const STRAIGHT: f32 = 0.1;
/// No tolerance goes below this, px.
const FLOOR: f32 = 0.03;

/// Fitter settings, so trials can vary them without code changes.
#[derive(Clone, Copy, Debug)]
pub struct Params {
    /// Per-side tolerance: this share of the local stroke width, clamped to
    /// [min_tol, max_tol] px. Both sides together stay under the judge's 10%.
    pub width_share: f32,
    pub min_tol: f32,
    pub max_tol: f32,
    /// Reparametrization rounds per least-squares fit.
    pub rounds: usize,
    /// Weight of the second-difference penalty on the control polygon.
    pub smooth: f32,
    /// Radians of turning one pixel of length counts as when placing the
    /// starting segment boundaries.
    pub length_weight: f32,
    /// Coarse grid step in display pixels; finer levels divide it.
    pub base: f32,
    /// Tolerance kept back for snapping, as a share of the grid step.
    pub snap_share: f32,
    /// Try dropping points from each fitted chain.
    pub prune: bool,
}
pub const PARAMS: Params = Params {
    width_share: 0.1,
    min_tol: 0.25,
    max_tol: 0.6,
    rounds: 5,
    smooth: 1e-3,
    length_weight: 0.5,
    base: 0.25,
    snap_share: 0.,
    prune: true,
};
/// Closed chains without corners above this size get a seam point instead,
/// to keep the solve banded.
const DENSE_MAX: usize = 48;
/// Attempts per grid level before trying the next one.
pub const ATTEMPTS: usize = 4;

/// One word's stored contours on one grid level, in grid steps from the
/// word's origin in page pixels.
#[derive(Clone, Debug)]
pub struct Fit {
    pub grid: Grid,
    pub contours: Vec<StoredContour>,
}
impl Fit {
    pub fn points(&self) -> usize {
        self.contours.iter().map(Vec::len).sum()
    }
    /// Stored points in font units, `true` for on-curve.
    pub fn stored(&self, base: f32, scale: f32) -> Vec<(Pt, Kind)> {
        let u = self.grid.units(base, scale);
        self.contours.iter().flatten().map(|s| (s.at.font(u), s.kind)).collect()
    }
    /// The outline a reader rebuilds, in font units.
    pub fn outline(&self, base: f32, scale: f32) -> Outline {
        grid::decode(&self.contours, self.grid.units(base, scale))
    }
}

/// The fit's grid says how it was made: `Grid::Units` is the exact original,
/// kept when every refit failed.
#[derive(Clone, Debug)]
pub struct Encoded {
    pub fit: Fit,
    /// Which attempt on the fit's grid level made it, from 1.
    pub attempt: usize,
    /// The judge's verdict on `fit` as a reader rebuilds it.
    pub report: Report,
}

/// Fit loosely on the coarse grid, then tighten only where the judge finds a
/// failure: each failing spot halves the tolerance around it, and repeated
/// failures there compound. A topology failure tightens the whole word.
/// Then the same on the fine grid, then the original points.
pub fn encode(word: &Outline, r: &Reference, limits: &Limits, p: &Params) -> Encoded {
    let scale = r.frame().scale;
    let judge = |fit: Fit, attempt: usize| {
        let (report, spots) = r.judge_spots(&fit.outline(p.base, scale), limits);
        (Encoded { fit, attempt, report }, spots)
    };
    let refits = [Grid::Coarse, Grid::Fine].into_iter().flat_map(|g| (1..=ATTEMPTS).map(move |a| (g, a)));
    let mut focus: Vec<(Spot, f32)> = Vec::new();
    let mut slack = 1.;
    for (g, attempt) in refits {
        let (e, spots) = judge(refit(word, r, slack, p, &focus, g), attempt);
        if e.report.passes(limits) {
            return e;
        }
        if matches!(e.report.topology, Topology::Changed { .. }) {
            slack *= 0.6;
        }
        focus.extend(spots.into_iter().map(|s| (s, 0.5)));
    }
    judge(original(word), 1).0
}

/// The original points in font units: always exact.
pub fn original(word: &Outline) -> Fit {
    Fit { grid: Grid::Units, contours: word.0.iter().map(|c| grid::stored_original(c, 1.)).collect() }
}

#[derive(Clone, Copy)]
pub(crate) struct Node {
    pub p: Pt,
    pub tol: f32,
    pub vertex: bool,
}

/// Spots to tighten, each with the factor applied to tolerances inside it.
pub type Focus = [(Spot, f32)];

/// Refits every contour of `word` on grid level `g`. `slack` scales all
/// tolerances; a contour too small to fit keeps its original points.
pub fn refit(word: &Outline, r: &Reference, slack: f32, p: &Params, focus: &Focus, g: Grid) -> Fit {
    let f = *r.frame();
    let u = g.units(p.base, f.scale);
    // Frame pixels plus the frame origin are page pixels from the word's
    // origin, which the grid is anchored to.
    let snap = |(q, kind): (Pt, Kind)| Stored { at: GridPt::snap((q + f.origin) * (1. / f.scale), u), kind };
    let contours = word
        .0
        .iter()
        .map(|c| match fit_contour(c, r, slack, p, focus, u * f.scale) {
            Some(kept) => kept.into_iter().map(snap).collect(),
            None => grid::stored_original(c, u),
        })
        .collect();
    Fit { grid: g, contours }
}

fn nodes(c: &Contour, r: &Reference, slack: f32, prm: &Params, focus: &Focus, step: f32) -> Vec<Node> {
    let f = r.frame();
    let pts: Vec<(Pt, bool)> = c
        .pieces()
        .flat_map(|(a, seg)| {
            let a = f.px(a);
            let corners: Vec<Pt> = std::iter::once(a).chain(seg.map(|p| f.px(p)).flatten(a, 0.01)).collect();
            corners
                .windows(2)
                .enumerate()
                .flat_map(|(w, ab)| {
                    let (a, b) = (ab[0], ab[1]);
                    let n = ((b - a).len() / SPACING).ceil().max(1.) as usize;
                    (0..n).map(move |i| (a + (b - a) * (i as f32 / n as f32), w == 0 && i == 0))
                })
                .collect::<Vec<_>>()
        })
        .collect();
    let n = pts.len();
    let snap_room = prm.snap_share * step;
    (0..n)
        .map(|i| {
            let (p, vertex) = pts[i];
            let tangent = (pts[(i + 1) % n].0 - pts[(i + n - 1) % n].0).unit();
            let tol = tangent
                .and_then(|t| {
                    let n = t.perp();
                    let inward = if r.inked(p + n * 0.1) { n } else { n * -1. };
                    r.width(p, inward)
                })
                .map_or(prm.max_tol, |w| (prm.width_share * w).clamp(prm.min_tol, prm.max_tol));
            let local: f32 = focus
                .iter()
                .filter(|(s, _)| (s.at - p).len() <= s.radius)
                .map(|(_, k)| *k)
                .product();
            Node {
                p,
                tol: (tol * slack * local - snap_room).max(FLOOR),
                vertex,
            }
        })
        .collect()
}

fn turn(a: Pt, b: Pt) -> f32 {
    a.cross(b).atan2(a.dot(b)).abs()
}

/// Corner indices: turns of at least `CORNER_ANGLE` between chords
/// `CORNER_REACH` back and ahead, local maxima only, snapped to the nearest
/// original vertex so the corner keeps its exact tip.
fn corners(q: &[Node]) -> Vec<usize> {
    let n = q.len();
    let k = (CORNER_REACH / SPACING) as usize;
    let at = |i: usize, k: usize| turn(q[i].p - q[(i + n - k) % n].p, q[(i + k) % n].p - q[i].p);
    let angle: Vec<f32> = (0..n).map(|i| at(i, k)).collect();
    let mut out: Vec<usize> = (0..n)
        .filter(|&i| {
            angle[i] >= CORNER_ANGLE
                && (1..=k).all(|d| angle[i] >= angle[(i + d) % n] && angle[i] > angle[(i + n - d) % n])
        })
        .map(|i| {
            (0..=k / 2)
                .flat_map(|d| [(i + d) % n, (i + n - d) % n])
                .filter(|&j| q[j].vertex)
                .max_by(|&a, &b| at(a, 2).total_cmp(&at(b, 2)))
                .unwrap_or(i)
        })
        .collect();
    out.sort_unstable();
    out.dedup();
    out
}

/// Stored points of one contour in frame pixels; None when the contour is
/// too small to refit.
fn fit_contour(c: &Contour, r: &Reference, slack: f32, p: &Params, focus: &Focus, step: f32) -> Option<Vec<(Pt, Kind)>> {
    let q = nodes(c, r, slack, p, focus, step);
    let n = q.len();
    if n < 16 {
        return None;
    }
    let found = corners(&q);
    let cs = if found.is_empty() {
        if let Some(c) = fit_closed(&q, p) {
            return Some(c.into_iter().map(|p| (p, Kind::Quad)).collect());
        }
        // Seam at the sharpest turn: an explicit point the curve passes.
        let k = 2;
        let t = |i: usize| turn(q[i].p - q[(i + n - k) % n].p, q[(i + k) % n].p - q[i].p);
        vec![(0..n).max_by(|&a, &b| t(a).total_cmp(&t(b)))?]
    } else {
        found
    };
    let spans: Option<Vec<Vec<(Pt, Kind)>>> = cs
        .iter()
        .enumerate()
        .map(|(j, &a)| {
            let b = cs[(j + 1) % cs.len()];
            let len = if b > a { b - a } else { b + n - a };
            let span: Vec<Node> = (0..=len).map(|i| q[(a + i) % n]).collect();
            let offs = fit_open(&span, p)?;
            Some(std::iter::once((q[a].p, Kind::On)).chain(offs.into_iter().map(|p| (p, Kind::Quad))).collect())
        })
        .collect();
    Some(spans?.concat())
}

/// A quadratic chain of off-curve points `c`, between fixed ends or closed.
struct Chain2<'a> {
    c: &'a [Pt],
    ends: Option<(Pt, Pt)>,
}
impl Chain2<'_> {
    fn n(&self) -> usize {
        self.c.len()
    }
    /// Start, control and end of segment `s`.
    fn seg(&self, s: usize) -> (Pt, Pt, Pt) {
        let n = self.n();
        let c = self.c;
        match self.ends {
            Some((a, b)) => (
                if s == 0 { a } else { (c[s - 1] + c[s]) * 0.5 },
                c[s],
                if s == n - 1 { b } else { (c[s] + c[s + 1]) * 0.5 },
            ),
            None => ((c[(s + n - 1) % n] + c[s]) * 0.5, c[s], (c[s] + c[(s + 1) % n]) * 0.5),
        }
    }
    /// Weights of segment `s` at `t` on the unknowns, plus the fixed part.
    fn row(&self, s: usize, t: f32) -> (Vec<(usize, f32)>, Pt) {
        let n = self.n();
        let (a, b, d) = ((1. - t) * (1. - t), 2. * t * (1. - t), t * t);
        match self.ends {
            Some((pa, pb)) => {
                let (start, fixed_a) = if s == 0 { (vec![], pa * a) } else { (vec![(s - 1, a / 2.), (s, a / 2.)], Pt::default()) };
                let (end, fixed_b) = if s == n - 1 { (vec![], pb * d) } else { (vec![(s, d / 2.), (s + 1, d / 2.)], Pt::default()) };
                ([start, vec![(s, b)], end].concat(), fixed_a + fixed_b)
            }
            None => (vec![((s + n - 1) % n, a / 2.), (s, a / 2. + b + d / 2.), ((s + 1) % n, d / 2.)], Pt::default()),
        }
    }
    fn at(&self, s: usize, t: f32) -> Pt {
        let (a, c, b) = self.seg(s);
        a * ((1. - t) * (1. - t)) + c * (2. * t * (1. - t)) + b * (t * t)
    }
    /// Nearest parameter on segments around `s`, starting from `t`.
    fn project(&self, q: Pt, s: usize, t: f32) -> (usize, f32, f32) {
        let n = self.n();
        let near: Vec<usize> = match self.ends {
            Some(_) => (s.saturating_sub(1)..=(s + 1).min(n - 1)).collect(),
            None => vec![(s + n - 1) % n, s, (s + 1) % n],
        };
        near.into_iter()
            .map(|k| {
                let (a, c, b) = self.seg(k);
                let before = k < s || (self.ends.is_none() && k == (s + n - 1) % n && k != s);
                let t0 = if k == s { t } else if before { 1. } else { 0. };
                let t = (0..4).try_fold(t0, |t, _| {
                    let p = self.at(k, t);
                    let d1 = (c - a) * (2. * (1. - t)) + (b - c) * (2. * t);
                    let d2 = (a - c * 2. + b) * 2.;
                    let h = d1.dot(d1) + (p - q).dot(d2);
                    if h.abs() < 1e-9 { Err(t) } else { Ok((t - (p - q).dot(d1) / h).clamp(0., 1.)) }
                });
                let t = t.unwrap_or_else(|t| t);
                (k, t, (self.at(k, t) - q).len())
            })
            .min_by(|a, b| a.2.total_cmp(&b.2))
            .expect("at least one segment")
    }
}

/// Normal equations of the chain's least squares. Open chains only couple
/// points within two places, so they keep a band; closed chains are small.
enum Normal {
    Banded { n: usize, a: Vec<f64> },
    Dense { n: usize, a: Vec<f64> },
}
const BAND: usize = 2;
impl Normal {
    fn new(n: usize, closed: bool) -> Self {
        if closed {
            Normal::Dense { n, a: vec![0.; n * n] }
        } else {
            Normal::Banded { n, a: vec![0.; n * (2 * BAND + 1)] }
        }
    }
    fn add(&mut self, i: usize, j: usize, v: f64) {
        match self {
            Normal::Banded { a, .. } => a[i * (2 * BAND + 1) + (j + BAND - i)] += v,
            Normal::Dense { n, a } => a[i * *n + j] += v,
        }
    }
    /// Solves for two right-hand sides at once.
    fn solve(self, b: Vec<(f64, f64)>) -> Option<Vec<Pt>> {
        let x = match self {
            Normal::Banded { n, a } => banded(a, b, n),
            Normal::Dense { n, a } => dense(a, b, n),
        }?;
        Some(x.into_iter().map(|(x, y)| Pt::new(x as f32, y as f32)).collect())
    }
}

/// Symmetric positive definite band: elimination without pivoting.
fn banded(mut a: Vec<f64>, mut b: Vec<(f64, f64)>, n: usize) -> Option<Vec<(f64, f64)>> {
    let w = 2 * BAND + 1;
    let at = |i: usize, j: usize| i * w + (j + BAND - i);
    for col in 0..n {
        let d = a[at(col, col)];
        if d.abs() < 1e-12 {
            return None;
        }
        for r in col + 1..(col + BAND + 1).min(n) {
            let f = a[at(r, col)] / d;
            for k in col..(col + BAND + 1).min(n) {
                a[at(r, k)] -= f * a[at(col, k)];
            }
            b[r].0 -= f * b[col].0;
            b[r].1 -= f * b[col].1;
        }
    }
    let mut x = vec![(0f64, 0f64); n];
    for r in (0..n).rev() {
        let (sx, sy) = (r + 1..(r + BAND + 1).min(n)).fold(b[r], |(sx, sy), k| (sx - a[at(r, k)] * x[k].0, sy - a[at(r, k)] * x[k].1));
        x[r] = (sx / a[at(r, r)], sy / a[at(r, r)]);
    }
    Some(x)
}

/// Gaussian elimination with partial pivoting.
fn dense(mut a: Vec<f64>, mut b: Vec<(f64, f64)>, n: usize) -> Option<Vec<(f64, f64)>> {
    for col in 0..n {
        let piv = (col..n).max_by(|&x, &y| a[x * n + col].abs().total_cmp(&a[y * n + col].abs()))?;
        if piv != col {
            for k in 0..n {
                a.swap(piv * n + k, col * n + k);
            }
            b.swap(piv, col);
        }
        if a[col * n + col].abs() < 1e-12 {
            return None;
        }
        for r in col + 1..n {
            let f = a[r * n + col] / a[col * n + col];
            for k in col..n {
                a[r * n + k] -= f * a[col * n + k];
            }
            b[r].0 -= f * b[col].0;
            b[r].1 -= f * b[col].1;
        }
    }
    let mut x = vec![(0f64, 0f64); n];
    for r in (0..n).rev() {
        let (sx, sy) = (r + 1..n).fold(b[r], |(sx, sy), k| (sx - a[r * n + k] * x[k].0, sy - a[r * n + k] * x[k].1));
        x[r] = (sx / a[r * n + r], sy / a[r * n + r]);
    }
    Some(x)
}

/// Segment index and parameter of each sample.
type Params2 = Vec<(usize, f32)>;

/// Starting parameters: each segment gets an equal share of turning plus a
/// little length, so long flat runs need few segments and tight bends more.
fn init_params(q: &[Node], n: usize, closed: bool, p: &Params) -> Params2 {
    let m = q.len();
    let k = 4;
    let dir = |i: usize| {
        let (a, b) = if closed {
            (q[(i + m - k) % m].p, q[(i + k) % m].p)
        } else {
            (q[i.saturating_sub(k)].p, q[(i + k).min(m - 1)].p)
        };
        (b - a).unit()
    };
    let dirs: Vec<Option<Pt>> = (0..m).map(dir).collect();
    let steps: Vec<f32> = (1..m)
        .map(|i| {
            let turn = match (dirs[i - 1], dirs[i]) {
                (Some(a), Some(b)) => a.cross(b).atan2(a.dot(b)).abs(),
                _ => 0.,
            };
            turn + p.length_weight * SPACING
        })
        .collect();
    let total: f32 = steps.iter().sum::<f32>().max(1e-6);
    let span = if closed { total * m as f32 / (m - 1) as f32 } else { total };
    std::iter::once(0.)
        .chain(steps.iter().scan(0., |acc, s| {
            *acc += s;
            Some(*acc)
        }))
        .map(|cum| {
            let u = cum / span * n as f32;
            let s = (u as usize).min(n - 1);
            (s, (u - s as f32).min(1.))
        })
        .collect()
}

/// Least squares for `n` off-curve points from starting parameters, with
/// reparametrization rounds.
fn optimize(q: &[Node], n: usize, ends: Option<(Pt, Pt)>, p: &Params, start: Params2) -> Option<(Vec<Pt>, Params2)> {
    let lambda = (p.smooth * q.len() as f32 / n as f32) as f64;
    // Smoothness: penalize second differences of the control polygon.
    let triples: Vec<[usize; 3]> = match ends {
        Some(_) => (1..n.saturating_sub(1)).map(|j| [j - 1, j, j + 1]).collect(),
        None if n >= 3 => (0..n).map(|j| [(j + n - 1) % n, j, (j + 1) % n]).collect(),
        None => Vec::new(),
    };
    (0..p.rounds).try_fold((vec![Pt::default(); n], start), |(c, param), _| {
        let chain = Chain2 { c: &c, ends };
        let mut a = Normal::new(n, ends.is_none());
        let mut rhs = vec![(0f64, 0f64); n];
        for (node, &(s, t)) in q.iter().zip(&param) {
            let (row, fixed) = chain.row(s, t);
            let w = (p.max_tol / node.tol).powi(2) as f64;
            let target = node.p - fixed;
            for &(i, vi) in &row {
                rhs[i].0 += w * vi as f64 * target.x as f64;
                rhs[i].1 += w * vi as f64 * target.y as f64;
                for &(j, vj) in &row {
                    a.add(i, j, w * (vi * vj) as f64);
                }
            }
        }
        for [x, y, z] in &triples {
            for (i, vi) in [(*x, 1.), (*y, -2.), (*z, 1.)] {
                for (j, vj) in [(*x, 1.), (*y, -2.), (*z, 1.)] {
                    a.add(i, j, lambda * vi * vj);
                }
            }
        }
        let c = a.solve(rhs)?;
        let chain = Chain2 { c: &c, ends };
        let param = q.iter().zip(&param).map(|(node, &(s, t))| { let (k, t, _) = chain.project(node.p, s, t); (k, t) }).collect();
        Some((c, param))
    })
}

/// Whether the chain stays within every sample's tolerance both ways and
/// keeps every bend.
fn fits(q: &[Node], c: &[Pt], param: &Params2, ends: Option<(Pt, Pt)>) -> bool {
    let m = q.len();
    let n = c.len();
    let chain = Chain2 { c, ends };
    // Never flatten: a nearly straight segment may only sit on nearly
    // straight data, mirroring the judge's curve rule with margin.
    let keeps_bends = || {
        (0..n).all(|s| {
            let (a, k, b) = chain.seg(s);
            let Some(t) = (b - a).unit() else { return true };
            let flat = t.cross(k - a).abs() / 2. < 0.08;
            !flat
                || (b - a).len() < 2.5
                || q.iter().zip(param).filter(|(_, p)| p.0 == s).all(|(node, _)| t.cross(node.p - a).abs() <= 0.12)
        })
    };
    let data_ok = || q.iter().zip(param).all(|(node, &(s, t))| (chain.at(s, t) - node.p).len() <= node.tol);
    // Curve to data: each curve point must lie near the samples assigned
    // around its segment, within their tolerance.
    let near = |a: usize, s: usize| a.abs_diff(s) <= 1 || (ends.is_none() && ((a + 1) % n == s || (s + 1) % n == a));
    let curve_ok = || {
        (0..n).all(|s| {
            let idx: Vec<usize> = (0..m).filter(|&i| near(param[i].0, s)).collect();
            (1..8).all(|k| {
                let p = chain.at(s, k as f32 / 8.);
                idx.iter().any(|&i| {
                    let j = if ends.is_some() { (i + 1).min(m - 1) } else { (i + 1) % m };
                    let (a, b) = (q[i].p, q[j].p);
                    let d = b - a;
                    let t = ((p - a).dot(d) / d.dot(d).max(1e-12)).clamp(0., 1.);
                    (a + d * t - p).len() <= q[i].tol + 0.01
                })
            })
        })
    };
    keeps_bends() && data_ok() && curve_ok()
}

fn solve(q: &[Node], n: usize, ends: Option<(Pt, Pt)>, p: &Params, start: Params2) -> Option<(Vec<Pt>, Params2)> {
    optimize(q, n, ends, p, start).filter(|(c, param)| fits(q, c, param, ends))
}

/// Smallest chain that fits: grow the count until it fits, then search down.
fn smallest(q: &[Node], lo: usize, cap: usize, ends: Option<(Pt, Pt)>, p: &Params) -> Option<(Vec<Pt>, Params2)> {
    let closed = ends.is_none();
    let fit = |n: usize| solve(q, n, ends, p, init_params(q, n, closed, p));
    let (mut best, mut fail) = {
        let mut n = lo;
        let mut fail = lo - 1;
        loop {
            if n > cap {
                return None;
            }
            if let Some(c) = fit(n) {
                break (c, fail);
            }
            fail = n;
            n = (n * 3 / 2).max(n + 1);
        }
    };
    while best.0.len() - fail > 1 {
        let mid = (fail + best.0.len()) / 2;
        match fit(mid) {
            Some(c) => best = c,
            None => fail = mid,
        }
    }
    Some(best)
}

/// Removes control points one at a time, re-solving from the current
/// parameters so the neighbours absorb the removed point's span, while the
/// chain still fits. Tries the flattest points of the control polygon first.
fn prune(q: &[Node], ends: (Pt, Pt), p: &Params, best: (Vec<Pt>, Params2)) -> (Vec<Pt>, Params2) {
    const TRIES: usize = 3;
    let (c, param) = &best;
    let n = c.len();
    if n < 2 {
        return best;
    }
    let at = |j: isize| if j < 0 { ends.0 } else if j as usize >= n { ends.1 } else { c[j as usize] };
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by(|&x, &y| {
        let bend = |j: usize| (at(j as isize - 1) - at(j as isize) * 2. + at(j as isize + 1)).len();
        bend(x).total_cmp(&bend(y))
    });
    let without = |j: usize| -> Params2 {
        param
            .iter()
            .map(|&(s, t)| match s.cmp(&j) {
                std::cmp::Ordering::Less => (s, t),
                std::cmp::Ordering::Equal if t < 0.5 && j > 0 => (j - 1, 1.),
                std::cmp::Ordering::Equal if j + 1 < n => (j, 0.),
                std::cmp::Ordering::Equal => (j - 1, 1.),
                std::cmp::Ordering::Greater => (s - 1, t),
            })
            .collect()
    };
    order
        .into_iter()
        .take(TRIES)
        .find_map(|j| solve(q, n - 1, Some(ends), p, without(j)))
        .map_or(best, |smaller| prune(q, ends, p, smaller))
}

/// Off-curve points of one span between two explicit on-curve points.
pub(crate) fn fit_open(span: &[Node], p: &Params) -> Option<Vec<Pt>> {
    let (a, b) = (span[0].p, span[span.len() - 1].p);
    let straight = (b - a)
        .unit()
        .is_some_and(|t| span.iter().all(|n| t.cross(n.p - a).abs() <= n.tol.min(STRAIGHT)));
    if straight {
        return Some(Vec::new());
    }
    let cap = (span.len() / 4).max(2);
    let found = smallest(span, 1, cap, Some((a, b)), p)?;
    Some(if p.prune { prune(span, (a, b), p, found) } else { found }.0)
}

/// Off-curve points of one span with at least `lo` of them, for when
/// something else carried by the same knots needs more than the curve does.
pub(crate) fn fit_open_with(span: &[Node], p: &Params, lo: usize) -> Option<Vec<Pt>> {
    let (a, b) = (span[0].p, span[span.len() - 1].p);
    Some(smallest(span, lo.max(1), (span.len() / 2).max(lo), Some((a, b)), p)?.0)
}

fn fit_closed(q: &[Node], p: &Params) -> Option<Vec<Pt>> {
    Some(smallest(q, 3, DENSE_MAX.min(q.len() / 4), None, p)?.0)
}
