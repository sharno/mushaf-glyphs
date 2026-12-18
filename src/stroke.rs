//! Stroke model: every ink part as centre lines, each with a radius profile.
//! The union of discs swept along the centre lines rebuilds the ink.
//!
//! Centre lines come from the medial axis, approximated by a constrained
//! Delaunay triangulation of the densely sampled, cleaned outline: each ink
//! triangle's circumcircle touches the outline at its three corners, and
//! triangles sharing an inner edge are neighbours on the axis. Short spurs
//! from bumps in the outline are pruned before fitting.

use crate::fit::{Node, PARAMS, fit_open, fit_open_with};
use crate::outline::{Contour, Outline, Pt, Seg};
use crate::raster::Frame;
use i_overlay::core::fill_rule::FillRule;
use i_overlay::float::simplify::SimplifyShape;
use spade::handles::{DirectedEdgeHandle, FixedFaceHandle, InnerTag};
use spade::{CdtEdge, ConstrainedDelaunayTriangulation, Point2, Triangulation};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};

/// Outline samples are at most this far apart, px.
const SAMPLE: f32 = 0.5;
/// Centre lines are resampled at this spacing for fitting, px. It matches
/// the outline fitter's own sample spacing.
const STEP: f32 = 0.25;
/// Discs are placed this far apart along a centre line when rebuilding, px.
const DISC: f32 = 0.5;
/// Polygon sides per disc.
const SIDES: usize = 16;

#[derive(Clone, Copy, Debug)]
pub struct Tolerances {
    /// Centre line distance from the chordal axis, px.
    pub centre: f32,
    /// Radius error, px. The stroke width changes by twice this.
    pub radius: f32,
    /// A spur is pruned when its discs reach at most this far past the disc
    /// at its junction, px.
    pub spur: f32,
    /// Grid steps for stored centre points and radii, px.
    pub grid: f32,
    pub radius_grid: f32,
}
pub const TOL: Tolerances = Tolerances { centre: 0.3, radius: 0.2, spur: 0.3, grid: 0.25, radius_grid: 0.125 };

/// One ink part: its outer ring, then its holes, px.
pub type Shape = Vec<Vec<Pt>>;

/// A raw centre line with the disc radius at each point, px.
#[derive(Clone, Debug)]
pub struct Branch {
    pub axis: Vec<Pt>,
    pub radius: Vec<f32>,
}

/// A centre point with its disc radius, px.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Knot {
    pub at: Pt,
    pub r: f32,
}
impl Knot {
    fn mid(self, o: Self) -> Self {
        Self { at: (self.at + o.at) * 0.5, r: (self.r + o.r) * 0.5 }
    }
}

/// A fitted stroke in px: one quadratic chain in (x, y, radius) from
/// `start` to `end`, both on the curve. The controls join at their
/// midpoints, as in TrueType.
#[derive(Clone, Debug)]
pub struct Stroke {
    pub start: Knot,
    pub controls: Vec<Knot>,
    pub end: Knot,
}
impl Stroke {
    /// Every stored knot in order: start, controls, end.
    pub fn knots(&self) -> impl Iterator<Item = &Knot> {
        std::iter::once(&self.start).chain(&self.controls).chain(std::iter::once(&self.end))
    }
    /// Start, control and end of each quadratic piece; a stroke without
    /// controls is one straight piece, given with its midpoint as control.
    fn pieces(&self) -> Vec<[Knot; 3]> {
        let c = &self.controls;
        if c.is_empty() {
            return vec![[self.start, self.start.mid(self.end), self.end]];
        }
        (0..c.len())
            .map(|i| [if i == 0 { self.start } else { c[i - 1].mid(c[i]) }, c[i], c.get(i + 1).map_or(self.end, |&next| c[i].mid(next))])
            .collect()
    }
    /// The knot (position and radius) on the curve nearest to `p`.
    fn nearest(&self, p: Pt) -> Knot {
        self.pieces()
            .into_iter()
            .flat_map(|piece| (0..=32).map(move |k| bezier(piece, k as f32 / 32.)))
            .fold(self.start, |best, k| if (k.at - p).len() < (best.at - p).len() { k } else { best })
    }
}

fn bezier([a, c, b]: [Knot; 3], t: f32) -> Knot {
    let (u, v, w) = ((1. - t) * (1. - t), 2. * t * (1. - t), t * t);
    Knot { at: a.at * u + c.at * v + b.at * w, r: a.r * u + c.r * v + b.r * w }
}

/// The word's ink as non-overlapping parts, in frame px.
pub fn shapes(word: &Outline, f: &Frame) -> Vec<Shape> {
    let rings: Vec<Vec<[f64; 2]>> = word
        .0
        .iter()
        .map(|c| {
            let start = f.px(c.start);
            let pts: Vec<Pt> = std::iter::once(start)
                .chain(c.pieces().flat_map(|(a, seg)| seg.map(|p| f.px(p)).flatten(f.px(a), 0.02)))
                .collect();
            // The last point repeats the start.
            pts.split_last().map_or(&[][..], |(_, ring)| ring).iter().map(|p| [f64::from(p.x), f64::from(p.y)]).collect()
        })
        .collect();
    rings
        .simplify_shape(FillRule::NonZero)
        .into_iter()
        .map(|s| s.into_iter().map(|r| r.into_iter().map(|[x, y]| Pt::new(x as f32, y as f32)).collect()).collect())
        .collect()
}

/// Splits ring edges so no sample is more than `SAMPLE` from the next.
fn densify(ring: &[Pt]) -> Vec<Pt> {
    let n = ring.len();
    (0..n)
        .flat_map(|i| {
            let (a, b) = (ring[i], ring[(i + 1) % n]);
            let k = ((b - a).len() / SAMPLE).ceil().max(1.) as usize;
            (0..k).map(move |j| a + (b - a) * (j as f32 / k as f32))
        })
        .collect()
}

fn segment_distance(p: Pt, a: Pt, b: Pt) -> f32 {
    let d = b - a;
    let t = ((p - a).dot(d) / d.dot(d).max(1e-12)).clamp(0., 1.);
    (a + d * t - p).len()
}

/// Distance from `p` to the nearest outline edge.
fn clearance(shape: &Shape, p: Pt) -> f32 {
    shape
        .iter()
        .flat_map(|r| (0..r.len()).map(move |i| segment_distance(p, r[i], r[(i + 1) % r.len()])))
        .fold(f32::INFINITY, f32::min)
}

/// The medial axis as an undirected graph of ink triangles.
struct Graph {
    at: Vec<Pt>,
    radius: Vec<f32>,
    adj: Vec<BTreeSet<usize>>,
}

type Cdt = ConstrainedDelaunayTriangulation<Point2<f64>>;
type Edge<'a> = DirectedEdgeHandle<'a, Point2<f64>, (), CdtEdge<()>, ()>;

fn pt(p: Point2<f64>) -> Pt {
    Pt::new(p.x as f32, p.y as f32)
}

fn graph(shape: &Shape) -> Option<Graph> {
    let rings: Vec<Vec<Pt>> = shape.iter().map(|r| densify(r)).collect();
    let (verts, edges) = rings.iter().fold((Vec::new(), Vec::new()), |(mut vs, mut es), r| {
        let base = vs.len();
        let n = r.len();
        vs.extend(r.iter().map(|p| Point2::new(f64::from(p.x), f64::from(p.y))));
        es.extend((0..n).map(|i| [base + i, base + (i + 1) % n]));
        (vs, es)
    });
    let cdt = Cdt::try_bulk_load_cdt(verts, edges, |_| {}).ok()?;
    let ink = ink_faces(&cdt);
    // An edge is inner when the ink continues on its other side.
    let inner = |e: &Edge| !e.is_constraint_edge() && e.rev().face().as_inner().is_some_and(|f| ink.contains(&f.fix()));
    // Sorted so the axis, and so every result, is the same on every run.
    let faces: Vec<FixedFaceHandle<InnerTag>> = {
        let mut fs: Vec<_> = ink.iter().copied().collect();
        fs.sort_by_key(|f| f.index());
        fs
    };
    let ids: HashMap<FixedFaceHandle<InnerTag>, usize> = faces.iter().enumerate().map(|(i, &f)| (f, i)).collect();
    // Each ink triangle's circumcircle touches the outline at its three
    // corners: a disc of the medial axis. A circumcentre outside the ink
    // (at a sharp corner) falls back to the centroid's clearance.
    let in_ink = |p: Pt| match cdt.locate(Point2::new(f64::from(p.x), f64::from(p.y))) {
        spade::PositionInTriangulation::OnFace(f) => ink.contains(&f),
        _ => false,
    };
    let (at, radius): (Vec<Pt>, Vec<f32>) = faces
        .iter()
        .map(|&f| {
            let face = cdt.face(f);
            let (c, r2) = face.circumcircle();
            let c = pt(c);
            if in_ink(c) {
                (c, r2.sqrt() as f32)
            } else {
                let g = pt(face.center());
                (g, clearance(&rings, g))
            }
        })
        .unzip();
    let adj = faces
        .iter()
        .map(|&f| cdt.face(f).adjacent_edges().into_iter().filter(|e| inner(e)).filter_map(|e| Some(ids[&e.rev().face().as_inner()?.fix()])).collect())
        .collect();
    Some(Graph { at, radius, adj })
}

/// Triangles inside the ink: crossing an outline edge flips inside and
/// outside, so ink is an odd number of crossings from the outer face.
/// Shortest crossing counts come from a 0-1 breadth-first search.
fn ink_faces(cdt: &Cdt) -> HashSet<FixedFaceHandle<InnerTag>> {
    let seeds = cdt.convex_hull().flat_map(|e| [e, e.rev()]).filter_map(|e| Some((e.face().as_inner()?.fix(), u32::from(e.is_constraint_edge()))));
    let mut queue: VecDeque<(FixedFaceHandle<InnerTag>, u32)> = seeds.collect();
    let mut depth: HashMap<FixedFaceHandle<InnerTag>, u32> = HashMap::new();
    while let Some((f, d)) = queue.pop_front() {
        if depth.get(&f).is_some_and(|&x| x <= d) {
            continue;
        }
        depth.insert(f, d);
        for e in cdt.face(f).adjacent_edges() {
            if let Some(n) = e.rev().face().as_inner() {
                if e.is_constraint_edge() {
                    queue.push_back((n.fix(), d + 1));
                } else {
                    queue.push_front((n.fix(), d));
                }
            }
        }
    }
    depth.into_iter().filter(|&(_, d)| d % 2 == 1).map(|(f, _)| f).collect()
}

impl Graph {
    /// Node paths between nodes of degree other than two, then pure cycles
    /// (which start and end at the same node).
    fn branches(&self) -> Vec<Vec<usize>> {
        let deg = |i: usize| self.adj[i].len();
        let key = |a: usize, b: usize| (a.min(b), a.max(b));
        // Follows unwalked edges through degree-two nodes until an end, or
        // back at the start on a cycle.
        let walk = |seen: &mut HashSet<(usize, usize)>, start: usize, first: usize| -> Vec<usize> {
            seen.insert(key(start, first));
            let steps = std::iter::successors(Some((start, first)), |&(prev, cur)| {
                if deg(cur) != 2 || cur == start {
                    return None;
                }
                let next = *self.adj[cur].iter().find(|&&n| n != prev && !seen.contains(&key(cur, n)))?;
                seen.insert(key(cur, next));
                Some((cur, next))
            });
            std::iter::once(start).chain(steps.map(|(_, cur)| cur)).collect()
        };
        // Walks start at every end, then at any degree-two node left over,
        // which lies on a cycle; each edge is walked once.
        let ends = (0..self.at.len()).filter(|&i| deg(i) > 0 && deg(i) != 2).flat_map(|e| self.adj[e].iter().map(move |&n| (e, n)));
        let cycles = (0..self.at.len()).filter(|&i| deg(i) == 2).filter_map(|i| Some((i, *self.adj[i].iter().next()?)));
        ends.chain(cycles)
            .fold((HashSet::new(), Vec::new()), |(mut seen, mut paths), (e, n)| {
                if !seen.contains(&key(e, n)) {
                    paths.push(walk(&mut seen, e, n));
                }
                (seen, paths)
            })
            .1
    }

    /// How far a spur's discs reach past the disc at its junction, px.
    fn reach(&self, path: &[usize]) -> f32 {
        let Some(&j) = path.first() else { return f32::NEG_INFINITY };
        path.iter()
            .map(|&i| (self.at[i] - self.at[j]).len() + self.radius[i] - self.radius[j])
            .fold(f32::NEG_INFINITY, f32::max)
    }

    /// Prunes the smallest spur at each junction while any reaches less than
    /// `limit` past its junction disc, one round at a time.
    fn prune(self, limit: f32) -> Self {
        let deg = |i: usize| self.adj[i].len();
        // Spurs as junction-first paths, the smallest per junction.
        let best: BTreeMap<usize, (Vec<usize>, f32)> = self
            .branches()
            .into_iter()
            .filter_map(|p| {
                let p = match (deg(*p.first()?), deg(*p.last()?)) {
                    (1, d) if d >= 3 => p.into_iter().rev().collect(),
                    (d, 1) if d >= 3 => p,
                    _ => return None,
                };
                let r = self.reach(&p);
                (r < limit).then_some((p, r))
            })
            .fold(BTreeMap::new(), |mut m, (p, r)| {
                if m.get(&p[0]).is_none_or(|(_, best)| r < *best) {
                    m.insert(p[0], (p, r));
                }
                m
            });
        if best.is_empty() {
            return self;
        }
        // Each spur loses its nodes past the junction, and the junction its
        // edge to it.
        let gone: BTreeSet<usize> = best.values().flat_map(|(p, _)| p[1..].iter().copied()).collect();
        let adj = self
            .adj
            .iter()
            .enumerate()
            .map(|(i, ns)| if gone.contains(&i) { BTreeSet::new() } else { ns.iter().copied().filter(|n| !gone.contains(n)).collect() })
            .collect();
        Self { adj, ..self }.prune(limit)
    }
}

/// Centre lines of one part, spurs pruned.
pub fn skeleton(shape: &Shape, t: &Tolerances) -> Vec<Branch> {
    graph(shape).map_or_else(Vec::new, |g| {
        let g = g.prune(t.spur);
        g.branches()
            .into_iter()
            .map(|p| Branch { axis: p.iter().map(|&i| g.at[i]).collect(), radius: p.iter().map(|&i| g.radius[i]).collect() })
            .collect()
    })
}

/// Points and radii every `STEP` px of arc length, ends included.
fn resample(b: &Branch) -> Vec<(Pt, f32)> {
    let cum: Vec<f32> = std::iter::once(0.)
        .chain(b.axis.windows(2).scan(0., |s, w| {
            *s += (w[1] - w[0]).len();
            Some(*s)
        }))
        .collect();
    let Some(&total) = cum.last().filter(|_| b.axis.len() >= 2) else { return Vec::new() };
    let n = (total / STEP).ceil().max(1.) as usize;
    (0..=n)
        .map(|k| {
            let s = total * k as f32 / n as f32;
            let i = cum.partition_point(|&c| c < s).clamp(1, cum.len() - 1);
            let span = (cum[i] - cum[i - 1]).max(1e-9);
            let t = ((s - cum[i - 1]) / span).clamp(0., 1.);
            (b.axis[i - 1] + (b.axis[i] - b.axis[i - 1]) * t, b.radius[i - 1] + (b.radius[i] - b.radius[i - 1]) * t)
        })
        .collect()
}

fn snap(p: Pt, g: f32) -> Pt {
    Pt::new((p.x / g).round() * g, (p.y / g).round() * g)
}

/// Which chain of a branch could not meet its tolerance.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unfit {
    /// The axis has fewer than two points.
    Empty,
    Centre,
    Radius,
}

/// Fits one branch with stored values snapped to the grid. The centre goes
/// through the axis points; the radii of its knots are then solved by least
/// squares on the same curve. When the radius misses its tolerance, the
/// centre is refitted tighter so it has more knots.
pub fn fit(b: &Branch, t: &Tolerances) -> Result<Stroke, Unfit> {
    let pts = resample(b);
    let [first, .., last] = pts.as_slice() else { return Err(Unfit::Empty) };
    let ends = (snap(first.0, t.grid), snap(last.0, t.grid));
    let nodes: Vec<Node> = pts.iter().map(|&(p, _)| Node { p, tol: t.centre, vertex: false }).collect();
    let knot = |at: Pt, r: f32| Knot { at, r: ((r / t.radius_grid).round() * t.radius_grid).max(0.) };
    let with_radii = |centre: Vec<Pt>| -> Option<Stroke> {
        let controls: Vec<Pt> = centre.into_iter().map(|p| snap(p, t.grid)).collect();
        let (r0, rs, r1) = solve_radii(ends.0, &controls, ends.1, &pts)?;
        let stroke = Stroke { start: knot(ends.0, r0), controls: controls.into_iter().zip(rs).map(|(p, r)| knot(p, r)).collect(), end: knot(ends.1, r1) };
        let worst = pts.iter().map(|&(p, r)| (stroke.nearest(p).r - r).abs()).fold(0f32, f32::max);
        (worst <= t.radius).then_some(stroke)
    };
    let centre = fit_open(&nodes, &PARAMS).ok_or(Unfit::Centre)?;
    let n = centre.len();
    // More knots than the centre needs, growing by about a quarter each time.
    let more = std::iter::successors(Some(n + 1), |&k| Some(k + (k / 4).max(1))).take_while(|&k| k <= (pts.len() / 2).max(n + 1));
    with_radii(centre).or_else(|| more.filter_map(|k| fit_open_with(&nodes, &PARAMS, k)).find_map(with_radii)).ok_or(Unfit::Radius)
}

/// Least-squares radii for the start, controls and end of a centre curve,
/// so each axis point's radius is matched at its nearest place on the
/// curve. A light penalty on second differences keeps unconstrained knots
/// in line.
fn solve_radii(start: Pt, controls: &[Pt], end: Pt, pts: &[(Pt, f32)]) -> Option<(f32, Vec<f32>, f32)> {
    let n = controls.len();
    let m = n + 2;
    let flat = |at: Pt| Knot { at, r: 0. };
    let probe = Stroke { start: flat(start), controls: controls.iter().map(|&p| flat(p)).collect(), end: flat(end) };
    let pieces = probe.pieces();
    // Radius weights of piece `k` at `t` on the unknowns: start is 0,
    // control i is i + 1, end is n + 1.
    let row = |k: usize, t: f32| -> Vec<(usize, f32)> {
        let (u, v, w) = ((1. - t) * (1. - t), 2. * t * (1. - t), t * t);
        if n == 0 {
            return vec![(0, u + v / 2.), (1, w + v / 2.)];
        }
        let from = if k == 0 { vec![(0, u)] } else { vec![(k, u / 2.), (k + 1, u / 2.)] };
        let to = if k == n - 1 { vec![(n + 1, w)] } else { vec![(k + 1, w / 2.), (k + 2, w / 2.)] };
        [from, vec![(k + 1, v)], to].concat()
    };
    let place = |p: Pt| {
        pieces
            .iter()
            .enumerate()
            .flat_map(|(k, &piece)| (0..=32).map(move |j| (k, j as f32 / 32., (bezier(piece, j as f32 / 32.).at - p).len())))
            .fold((0, 0., (start - p).len()), |best, c| if c.2 < best.2 { c } else { best })
    };
    let mut a = vec![0f64; m * m];
    let mut rhs = vec![0f64; m];
    for &(p, r) in pts {
        let (k, t, _) = place(p);
        let ws = row(k, t);
        for &(i, wi) in &ws {
            rhs[i] += f64::from(wi * r);
            for &(j, wj) in &ws {
                a[i * m + j] += f64::from(wi * wj);
            }
        }
    }
    for j in 1..m.saturating_sub(1) {
        for (x, vx) in [(j - 1, 1.), (j, -2.), (j + 1, 1.)] {
            for (y, vy) in [(j - 1, 1.), (j, -2.), (j + 1, 1.)] {
                a[x * m + y] += 1e-3 * vx * vy;
            }
        }
    }
    let x = gauss(a, rhs, m)?;
    let (&r0, rest) = x.split_first()?;
    let (&r1, rs) = rest.split_last()?;
    Some((r0, rs.to_vec(), r1))
}

/// Solves the dense system `a x = b` by Gaussian elimination with partial
/// pivoting.
fn gauss(mut a: Vec<f64>, mut b: Vec<f64>, m: usize) -> Option<Vec<f32>> {
    for c in 0..m {
        let p = (c..m).max_by(|&x, &y| a[x * m + c].abs().total_cmp(&a[y * m + c].abs()))?;
        if a[p * m + c].abs() < 1e-12 {
            return None;
        }
        for k in 0..m {
            a.swap(c * m + k, p * m + k);
        }
        b.swap(c, p);
        for r in c + 1..m {
            let f = a[r * m + c] / a[c * m + c];
            for k in c..m {
                a[r * m + k] -= f * a[c * m + k];
            }
            b[r] -= f * b[c];
        }
    }
    let x = (0..m).rev().fold(vec![0f64; m], |mut x, r| {
        x[r] = (b[r] - (r + 1..m).map(|k| a[r * m + k] * x[k]).sum::<f64>()) / a[r * m + r];
        x
    });
    Some(x.into_iter().map(|v| v as f32).collect())
}

/// Knots along the stroke, at most `DISC` px apart.
fn discs(s: &Stroke) -> Vec<(Pt, f32)> {
    let pieces = s.pieces();
    std::iter::once((s.start.at, s.start.r.max(0.)))
        .chain(pieces.into_iter().flat_map(|piece| {
            let [a, c, b] = piece;
            let steps = (((c.at - a.at).len() + (b.at - c.at).len()) / DISC).ceil().max(1.) as usize;
            (1..=steps).map(move |k| {
                let q = bezier(piece, k as f32 / steps as f32);
                (q.at, q.r.max(0.))
            })
        }))
        .collect()
}

/// Convex hull, counter-clockwise (Andrew's monotone chain).
fn hull(mut pts: Vec<Pt>) -> Vec<Pt> {
    pts.sort_by(|a, b| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)));
    let half = |pts: &mut dyn Iterator<Item = Pt>| {
        pts.fold(Vec::<Pt>::new(), |mut h, p| {
            while h.len() >= 2 && (h[h.len() - 1] - h[h.len() - 2]).cross(p - h[h.len() - 2]) <= 0. {
                h.pop();
            }
            h.push(p);
            h
        })
    };
    let lower = half(&mut pts.iter().copied());
    let upper = half(&mut pts.iter().rev().copied());
    [&lower[..lower.len().saturating_sub(1)], &upper[..upper.len().saturating_sub(1)]].concat()
}

fn disc(c: Pt, r: f32) -> impl Iterator<Item = Pt> {
    (0..SIDES).map(move |k| {
        let a = k as f32 / SIDES as f32 * std::f32::consts::TAU;
        c + Pt::new(a.cos(), a.sin()) * r
    })
}

/// The ink of the strokes, as an outline in font units.
pub fn rebuild(strokes: &[Stroke], f: &Frame) -> Outline {
    let pieces: Vec<Vec<[f64; 2]>> = strokes
        .iter()
        .flat_map(|s| {
            let ds = discs(s);
            let pairs: Vec<Vec<Pt>> = if ds.len() == 1 {
                vec![hull(disc(ds[0].0, ds[0].1).collect())]
            } else {
                ds.windows(2).map(|w| hull(disc(w[0].0, w[0].1).chain(disc(w[1].0, w[1].1)).collect())).collect()
            };
            pairs
        })
        .filter(|h| h.len() >= 3)
        .map(|h| h.into_iter().map(|p| [f64::from(p.x), f64::from(p.y)]).collect())
        .collect();
    let font = |p: Pt| (p + f.origin) * (1. / f.scale);
    Outline(
        pieces
            .simplify_shape(FillRule::NonZero)
            .into_iter()
            .flatten()
            .filter(|r| r.len() >= 3)
            .map(|r| {
                let pts: Vec<Pt> = r.into_iter().map(|[x, y]| font(Pt::new(x as f32, y as f32))).collect();
                Contour { start: pts[0], segs: pts[1..].iter().chain(std::iter::once(&pts[0])).map(|&p| Seg::Line(p)).collect() }
            })
            .collect(),
    )
}
