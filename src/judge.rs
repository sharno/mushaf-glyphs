//! The fixed yardstick. A candidate word is always judged against the
//! original QPC outline of the same occurrence, in display pixels of Hifz's
//! 1,200 px row.

use crate::cut;
use crate::outline::{Outline, Pt, Seg};
use crate::raster::{Frame, Mask, Parts, SS};
use std::collections::HashMap;
use crate::source::Scale;

#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// Largest distance from any visible edge of a letter body to the
    /// matching edge, both ways.
    pub shift_px: f32,
    /// The same for dots, marks and small openings; `None` holds them to
    /// `shift_px` too.
    pub mark_shift_px: Option<f32>,
    /// A stroke may change width by this fraction…
    pub stroke_rel: f32,
    /// …or by this many pixels, whichever is larger. Below a pixel the
    /// fraction alone would demand sub-antialiasing precision.
    pub stroke_abs_px: f32,
    /// Consecutive 1 px stroke samples that must fail before the word fails.
    /// One or two samples near a stroke's end are noise from the ray angle.
    pub stroke_run: u32,
    /// A straight candidate segment fails when the original bends by more
    /// than this across it.
    pub bend_px: f32,
    /// Where letters connect, the step between the ink just before and
    /// just after the connection may differ from the original's by this
    /// much. `None` leaves joins unchecked: only the shift limit holds them,
    /// so two neighbours may each move the full limit in opposite directions.
    pub join_px: Option<f32>,
    /// Ripple a candidate letter body's edge may add over the original's own
    /// (dots and marks are not read), px: across
    /// `RIPPLE_HALF` points either side of each edge point, how much farther
    /// the candidate's edge strays from a parabola than the original's. A
    /// whole piece moved or a gently different curve passes; a bumpy one
    /// fails. `None` leaves
    /// ripples unchecked: only the shift limit holds them.
    pub wobble_px: Option<f32>,
}
pub const LIMITS: Limits = Limits {
    shift_px: 1.0,
    mark_shift_px: None,
    stroke_rel: 0.10,
    stroke_abs_px: 0.25,
    stroke_run: 3,
    bend_px: 0.3,
    join_px: None,
    wobble_px: None,
};
impl Limits {
    pub fn shift_for(&self, ink: Ink) -> f32 {
        match ink {
            Ink::Body => self.shift_px,
            Ink::Mark => self.mark_shift_px.unwrap_or(self.shift_px),
        }
    }
}

/// What a contour draws: part of a letter body, or a dot, mark or small
/// opening. Bodies are contours at least `cut::SETTINGS.min_body_px`
/// across, the size `cut` takes for a letter body.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ink {
    Body,
    Mark,
}

/// Stroke widths may drift a little more (agreed 2026-12-18: tiny
/// differences in hand-drawn strokes are fine if the word looks the same).
/// Edges, curvature and topology stay as strict as `LIMITS`.
pub const LOOSE: Limits = Limits { stroke_rel: 0.15, stroke_abs_px: 0.5, ..LIMITS };

/// Distances are capped here; anything at the cap is "at least this far".
/// It stays above the largest shift limit, so a missing part still fails.
pub const FAR: f32 = 9.;
/// Largest shift limit: candidates are rastered in the original's frame,
/// which has 8 px of room around the word.
pub const MAX_SHIFT: f32 = 7.;
const CELL: f32 = 2.;
/// Flattening tolerance and sample spacing, in display pixels.
const FLAT: f32 = 0.02;
const STEP: f32 = 0.25;
const STROKE_STEP: f32 = 1.;
/// Strokes wider than this are blobs, not strokes.
const STROKE_MAX: f32 = 25.;
/// The far side must face the ray within this angle to count as a stroke.
const FACING: f32 = 0.82; // cos 35°
const CANDIDATE_FACING: f32 = 0.5; // cos 60°
/// Straight segments shorter than this cannot flatten a visible curve.
const FLAT_LEN: f32 = 3.;
/// Columns a join is read along, px from its cut line. The outermost lie
/// past the 0.25 px the cut pieces overlap, so each shows one piece only.
/// Pieces move on a 0.25 px grid, so these offsets never lie on a piece's
/// cut edge, and a crack of one grid step falls between two of them.
const JOIN_COLUMNS: [f32; 8] = [-0.4375, -0.3125, -0.1875, -0.0625, 0.0625, 0.1875, 0.3125, 0.4375];
/// Farthest a candidate edge may lie from the original's to be read as the
/// same edge, px: past the largest shift this check is meant for.
const JOIN_REACH: f32 = 3.;
/// How far either side of a cut an edge must stay flat to be read, px, and
/// the spacing it is read at: an edge rising more than one spacing between
/// two readings is steeper than 45°.
const JOIN_FLAT: f32 = 1.5;
const JOIN_FLAT_STEP: f32 = 0.25;
/// Ripples are read on original edge points this far apart, over windows of
/// this many points either side, where the original turns less than 45°.
const RIPPLE_STEP: f32 = 0.5;
const RIPPLE_HALF: usize = 6;
/// Farthest a candidate edge may lie along a point's normal to be read.
const RIPPLE_REACH: f32 = 2.5;

#[derive(Clone, Copy, Debug)]
struct Edge {
    a: Pt,
    b: Pt,
    /// Ink part on the filled side, 0 when unknown.
    part: u32,
    /// Enclosed opening on the empty side, 0 for none.
    hole: u32,
    contour: u32,
}

/// Flattened outline in display pixels with a uniform grid over its edges.
struct Shape {
    edges: Vec<Edge>,
    /// Edges per contour, as index ranges, in drawing order.
    contours: Vec<std::ops::Range<usize>>,
    grid: Vec<Vec<u32>>,
    gw: usize,
    gh: usize,
}

impl Shape {
    fn new(outline: &Outline, frame: &Frame) -> Self {
        let mut edges = Vec::new();
        let mut contours = Vec::new();
        for c in &outline.0 {
            let begin = edges.len();
            for (a, seg) in c.pieces() {
                let a = frame.px(a);
                seg.map(|p| frame.px(p)).flatten(a, FLAT).into_iter().fold(a, |from, to| {
                    push_line(&mut edges, from, to, contours.len());
                    to
                });
            }
            contours.push(begin..edges.len());
        }
        let gw = (frame.w as f32 / crate::raster::SS / CELL).ceil() as usize + 1;
        let gh = (frame.h as f32 / crate::raster::SS / CELL).ceil() as usize + 1;
        let mut grid = vec![Vec::new(); gw * gh];
        for (i, e) in edges.iter().enumerate() {
            let (x0, x1) = span(e.a.x.min(e.b.x), e.a.x.max(e.b.x), gw);
            let (y0, y1) = span(e.a.y.min(e.b.y), e.a.y.max(e.b.y), gh);
            for y in y0..=y1 {
                for x in x0..=x1 {
                    grid[y * gw + x].push(i as u32);
                }
            }
        }
        Self {
            edges,
            contours,
            grid,
            gw,
            gh,
        }
    }

    /// Nonzero winding number at `q` (counter-clockwise positive). An edge
    /// spans several cells, so each crossing counts only in the cell that
    /// holds it.
    fn winding(&self, q: Pt) -> i32 {
        let Some(row) = cell(q.y, self.gh) else { return 0 };
        let start = cell(q.x, self.gw).unwrap_or(0);
        let mut w = 0;
        for x in start..self.gw {
            for &i in &self.grid[row * self.gw + x] {
                let e = self.edges[i as usize];
                let up = e.a.y <= q.y && e.b.y > q.y;
                let down = e.b.y <= q.y && e.a.y > q.y;
                if !(up || down) {
                    continue;
                }
                let t = (q.y - e.a.y) / (e.b.y - e.a.y);
                let at = e.a.x + t * (e.b.x - e.a.x);
                let home = ((at / CELL).floor().max(0.) as usize).min(self.gw - 1);
                if at > q.x && home == x {
                    w += if up { 1 } else { -1 };
                }
            }
        }
        w
    }
    fn inked(&self, q: Pt) -> bool {
        self.winding(q) != 0
    }

    /// What each contour draws.
    fn inks(&self) -> Vec<Ink> {
        self.contours
            .iter()
            .map(|r| {
                let (lo, hi) = self.edges[r.clone()].iter().fold((Pt::new(f32::MAX, f32::MAX), Pt::new(f32::MIN, f32::MIN)), |(l, h), e| {
                    (Pt::new(l.x.min(e.a.x), l.y.min(e.a.y)), Pt::new(h.x.max(e.a.x), h.y.max(e.a.y)))
                });
                if (hi.x - lo.x).max(hi.y - lo.y) >= cut::SETTINGS.min_body_px { Ink::Body } else { Ink::Mark }
            })
            .collect()
    }

    /// Ink intervals, in increasing y, along the vertical line at `x` under
    /// the nonzero rule. Each edge counts on the half-open x range
    /// `[min, max)`, so a line through a vertex or along a vertical edge
    /// still counts every crossing once: fits sit on a 0.25 px grid, and a
    /// line through their points is common.
    fn column(&self, x: f32) -> Vec<(f32, f32)> {
        let Some(cx) = cell(x, self.gw) else { return Vec::new() };
        let mut ids: Vec<u32> = (0..self.gh).flat_map(|cy| self.grid[cy * self.gw + cx].iter().copied()).collect();
        ids.sort_unstable();
        ids.dedup();
        let mut hits: Vec<(f32, i32)> = ids
            .into_iter()
            .map(|i| self.edges[i as usize])
            .filter(|e| (e.a.x <= x && x < e.b.x) || (e.b.x <= x && x < e.a.x))
            .map(|e| (e.a.y + (x - e.a.x) / (e.b.x - e.a.x) * (e.b.y - e.a.y), if e.b.x > e.a.x { 1 } else { -1 }))
            .collect();
        hits.sort_by(|a, b| a.0.total_cmp(&b.0));
        hits.into_iter()
            .scan((0, 0f32), |(w, from), (y, dw)| {
                let before = *w;
                *w += dw;
                Some(match (before == 0, *w == 0) {
                    (true, false) => {
                        *from = y;
                        None
                    }
                    (false, true) => Some((*from, y)),
                    _ => None,
                })
            })
            .flatten()
            .collect()
    }

    /// Nearest point on an edge belonging to `part` (any part when 0),
    /// searched out to `FAR`.
    fn nearest(&self, p: Pt, part: u32) -> Option<(f32, Pt)> {
        self.nearest_where(p, |e| part == 0 || e.part == part)
    }
    fn nearest_edge(&self, p: Pt, keep: impl Fn(&Edge) -> bool) -> Option<Edge> {
        self.nearest_in(p, keep).map(|(_, _, e)| e)
    }
    fn nearest_where(&self, p: Pt, keep: impl Fn(&Edge) -> bool) -> Option<(f32, Pt)> {
        self.nearest_in(p, keep).map(|(d, q, _)| (d, q))
    }
    fn nearest_in(&self, p: Pt, keep: impl Fn(&Edge) -> bool) -> Option<(f32, Pt, Edge)> {
        let (cx, cy) = ((p.x / CELL).floor() as isize, (p.y / CELL).floor() as isize);
        let mut best: Option<(f32, Pt, Edge)> = None;
        let rings = (FAR / CELL).ceil() as isize + 1;
        for r in 0..=rings {
            if let Some((d, _, _)) = best
                && d <= (r - 1).max(0) as f32 * CELL
            {
                break;
            }
            for y in cy - r..=cy + r {
                for x in cx - r..=cx + r {
                    let ring = (y - cy).abs() == r || (x - cx).abs() == r;
                    if !ring || x < 0 || y < 0 || x >= self.gw as isize || y >= self.gh as isize {
                        continue;
                    }
                    for &i in &self.grid[y as usize * self.gw + x as usize] {
                        let e = self.edges[i as usize];
                        if !keep(&e) {
                            continue;
                        }
                        let q = closest(e, p);
                        let d = (q - p).len();
                        if best.is_none_or(|(b, _, _)| d < b) {
                            best = Some((d, q, e));
                        }
                    }
                }
            }
        }
        best.filter(|&(d, _, _)| d <= FAR)
    }

    /// Crossings of the segment `p + s·n`, `s ∈ [s0, s1]`, with their winding
    /// change, sorted by `s`.
    fn crossings(&self, p: Pt, n: Pt, s0: f32, s1: f32) -> Vec<(f32, i32, usize)> {
        let mut ids: Vec<u32> = cells_on(p + n * s0, p + n * s1, self.gw, self.gh)
            .into_iter()
            .flat_map(|c| self.grid[c].iter().copied())
            .collect();
        ids.sort_unstable();
        ids.dedup();
        let mut out = Vec::new();
        {
            for i in ids {
                let e = self.edges[i as usize];
                let d = e.b - e.a;
                let den = n.cross(d);
                if den.abs() < 1e-9 {
                    continue;
                }
                let w = e.a - p;
                let s = w.cross(d) / den;
                let u = w.cross(n) / den;
                if (0. ..1.).contains(&u) && s >= s0 && s <= s1 {
                    out.push((s, if d.cross(n) > 0. { 1 } else { -1 }, i as usize));
                }
            }
        }
        out.sort_by(|a, b| a.0.total_cmp(&b.0));
        out
    }

    /// Width of the ink entered at boundary point `p` along inward normal
    /// `n`: distance to where the nonzero winding returns to zero, so an
    /// overlapping contour inside the stroke does not end it. `None` unless
    /// the far side faces back across the stroke, which is what makes it a
    /// stroke rather than a corner or a blob.
    fn width(&self, p: Pt, n: Pt) -> Option<f32> {
        self.width_facing(p, n, FACING)
    }
    fn width_facing(&self, p: Pt, n: Pt, facing_min: f32) -> Option<f32> {
        let mut w = self.winding(p + n * 0.05);
        if w == 0 {
            return None;
        }
        for (s, dw, i) in self.crossings(p, n, 0.05, STROKE_MAX) {
            w += dw;
            if w == 0 {
                let e = self.edges[i];
                let facing = (e.b - e.a).unit()?.perp().dot(n).abs();
                return (facing >= facing_min).then_some(s);
            }
        }
        None
    }
    fn strokes(&self, step: f32, facing_min: f32) -> Vec<Stroke> {
        self.samples(step)
            .into_iter()
            .filter_map(|s| {
                Some(Stroke {
                    p: s.p,
                    inward: s.inward,
                    width: self.width_facing(s.p, s.inward, facing_min)?,
                    contour: s.contour,
                })
            })
            .collect()
    }

    /// Points every `step` px along the visible boundary, with the edge
    /// direction and the ink part. Edges with ink on both sides (overlapping
    /// contours) or neither side are not visible and are skipped.
    fn samples(&self, step: f32) -> Vec<Sample> {
        let mut out = Vec::new();
        for (ci, range) in self.contours.iter().enumerate() {
            let mut carry = 0.;
            for i in range.clone() {
                let e = self.edges[i];
                let d = e.b - e.a;
                let len = d.len();
                let Some(t) = d.unit() else { continue };
                let mut s = carry;
                while s < len {
                    let p = e.a + t * s;
                    let n = t.perp();
                    let (l, r) = (self.inked(p + n * 0.02), self.inked(p - n * 0.02));
                    if l != r {
                        out.push(Sample {
                            p,
                            inward: if l { n } else { n * -1. },
                            edge: i as u32,
                            contour: ci,
                        });
                    }
                    s += step;
                }
                carry = s - len;
            }
        }
        out
    }
}

#[derive(Clone, Copy, Debug)]
struct Sample {
    p: Pt,
    inward: Pt,
    /// Edge the sample lies on; its labels change with the gap closing.
    edge: u32,
    contour: usize,
}

/// A place where a candidate fails, in display pixels.
#[derive(Clone, Copy, Debug)]
pub struct Spot {
    pub at: Pt,
    pub radius: f32,
}

#[derive(Clone, Copy, Debug)]
struct Stroke {
    p: Pt,
    inward: Pt,
    width: f32,
    contour: usize,
}

fn push_line(edges: &mut Vec<Edge>, a: Pt, b: Pt, contour: usize) {
    if a != b {
        edges.push(Edge { a, b, part: 0, hole: 0, contour: contour as u32 })
    }
}
fn cell(v: f32, n: usize) -> Option<usize> {
    let c = (v / CELL).floor();
    (c >= 0. && (c as usize) < n).then_some(c as usize)
}
fn span(lo: f32, hi: f32, n: usize) -> (usize, usize) {
    let c = |v: f32| ((v / CELL).floor().max(0.) as usize).min(n - 1);
    (c(lo), c(hi))
}
fn closest(e: Edge, p: Pt) -> Pt {
    let d = e.b - e.a;
    let t = ((p - e.a).dot(d) / d.dot(d)).clamp(0., 1.);
    e.a + d * t
}
/// Grid cells a segment passes through (Amanatides–Woo traversal).
fn cells_on(a: Pt, b: Pt, gw: usize, gh: usize) -> Vec<usize> {
    // Clip to the grid first (Liang–Barsky): a far or non-finite end would
    // otherwise walk cells outside the grid without bound.
    let d = b - a;
    let (w, h) = (gw as f32 * CELL, gh as f32 * CELL);
    let clip = [(-d.x, a.x), (d.x, w - a.x), (-d.y, a.y), (d.y, h - a.y)].into_iter().try_fold((0f32, 1f32), |(t0, t1), (p, q)| {
        if p == 0. {
            (q >= 0.).then_some((t0, t1))
        } else {
            let r = q / p;
            let (t0, t1) = if p < 0. { (t0.max(r), t1) } else { (t0, t1.min(r)) };
            (t0 <= t1).then_some((t0, t1))
        }
    });
    let Some((t0, t1)) = clip.filter(|(t0, t1)| t0.is_finite() && t1.is_finite()) else { return Vec::new() };
    let (a, b) = (a + d * t0, a + d * t1);
    let cell = |v: f32, n: usize| ((v / CELL).floor() as isize).clamp(0, n as isize - 1);
    let (x0, y0) = (cell(a.x, gw), cell(a.y, gh));
    let (ex, ey) = (cell(b.x, gw), cell(b.y, gh));
    let (sx, sy) = (if d.x > 0. { 1 } else { -1 }, if d.y > 0. { 1 } else { -1 });
    let next = |v: f32, c: isize, s: isize, dv: f32| {
        if dv == 0. {
            f32::INFINITY
        } else {
            let edge = (c + if s > 0 { 1 } else { 0 }) as f32 * CELL;
            (edge - v) / dv
        }
    };
    let (dtx, dty) = (
        if d.x == 0. { f32::INFINITY } else { CELL / d.x.abs() },
        if d.y == 0. { f32::INFINITY } else { CELL / d.y.abs() },
    );
    // Exactly one cell step per grid line crossed between the clipped ends.
    let steps = (ex - x0).unsigned_abs() + (ey - y0).unsigned_abs();
    std::iter::successors(Some((x0, y0, next(a.x, x0, sx, d.x), next(a.y, y0, sy, d.y))), |&(x, y, tx, ty)| {
        Some(if (tx < ty && x != ex) || y == ey { (x + sx, y, tx + dtx, ty) } else { (x, y + sy, tx, ty + dty) })
    })
    .take(steps + 1)
    .map(|(x, y, _, _)| y as usize * gw + x as usize)
    .collect()
}

/// Labels each contour's edges with the ink part on the filled side and the
/// opening on the empty side, by probing the part rasters along it.
fn label_edges(shape: &mut Shape, parts: &Parts, w: u32, h: u32) {
    let at = |ids: &[u32], q: Pt| -> u32 {
        let (x, y) = ((q.x * SS).floor(), (q.y * SS).floor());
        if x < 0. || y < 0. || x as u32 >= w || y as u32 >= h {
            return 0;
        }
        ids[y as usize * w as usize + x as usize]
    };
    for range in shape.contours.clone() {
        // Ink parts: majority vote over the contour, so a contour touching
        // another part at one spot still gets its own label.
        let mut votes = HashMap::<u32, u32>::new();
        let stride = (range.len() / 24).max(1);
        for i in range.clone().step_by(stride) {
            let e = shape.edges[i];
            let Some(t) = (e.b - e.a).unit() else { continue };
            let m = (e.a + e.b) * 0.5;
            for n in [t.perp(), t.perp() * -1.] {
                let k = at(&parts.ink.id, m + n * 0.375);
                if k != 0 {
                    *votes.entry(k).or_default() += 1;
                }
            }
        }
        let part = votes.into_iter().max_by_key(|&(k, v)| (v, k)).map_or(0, |(k, _)| k);
        // Openings per edge: one contour can bound several openings where
        // a stroke touches itself.
        for e in &mut shape.edges[range] {
            e.part = part;
            e.hole = (e.b - e.a).unit().map_or(0, |t| {
                let m = (e.a + e.b) * 0.5;
                [t.perp(), t.perp() * -1.]
                    .into_iter()
                    .find(|&n| at(&parts.ink.id, m + n * 0.375) != 0)
                    .map_or(0, |n| at(&parts.holes.id, m - n * 0.75))
            });
        }
    }
}

/// Pairs regions across the two shapes by where their outlines lie: each
/// boundary sample votes for the region owning the nearest edge on the other
/// side. Unlike raster overlap this survives a whole-pixel move of a small dot.
/// `None` unless every region on both sides pairs one to one, which means no
/// dot, mark or opening appeared, vanished, merged or split.
fn pair(a: Side, b: Side, n: (u32, u32), key: fn(&Edge) -> u32) -> Option<Vec<u32>> {
    if n.0 != n.1 {
        return None;
    }
    let best = |from: Side, to: Side, n: u32| -> Vec<u32> {
        let mut votes = HashMap::<(u32, u32), u32>::new();
        for s in from.1 {
            let k = key(&from.0.edges[s.edge as usize]);
            if k == 0 {
                continue;
            }
            if let Some(e) = to.0.nearest_edge(s.p, |e| key(e) != 0) {
                *votes.entry((k, key(&e))).or_default() += 1;
            }
        }
        let mut best = vec![(0u32, 0u32); n as usize + 1];
        for ((x, y), v) in votes {
            if (v, y) > (best[x as usize].1, best[x as usize].0) {
                best[x as usize] = (y, v);
            }
        }
        best.into_iter().map(|(y, _)| y).collect()
    };
    let forward = best(a, b, n.0);
    let back = best(b, a, n.1);
    (1..=n.0)
        .all(|x| {
            let y = forward[x as usize];
            y != 0 && back[y as usize] == x
        })
        .then_some(forward)
}
type Side<'a> = (&'a Shape, &'a [Sample]);

/// The interval holding `y`, else the nearest one.
fn around(intervals: &[(f32, f32)], y: f32) -> Option<(f32, f32)> {
    let gap = |&(a, b): &(f32, f32)| if (a..=b).contains(&y) { 0. } else { (a - y).abs().min((b - y).abs()) };
    intervals.iter().copied().min_by(|p, q| gap(p).total_cmp(&gap(q)))
}

/// A connection where `cut::letters` separates two letters, in display
/// pixels: the cut line, the middle of its ink, and the original's ink
/// interval along each of `JOIN_COLUMNS`.
#[derive(Clone, Debug)]
struct Join {
    x: f32,
    mid: f32,
    columns: [(f32, (f32, f32)); JOIN_COLUMNS.len()],
    /// Whether the original's top and bottom edges run flatter than 45°
    /// for `JOIN_FLAT` px either side of the cut. Only those are read: where
    /// a connection meets a stem or a corner, a sideways move the shift
    /// check allows reads as a large vertical step.
    flat: (bool, bool),
}
impl Join {
    /// The step compares the outermost columns, one on each side of the
    /// cut. Each flat original edge there is matched to the candidate's nearest
    /// edge of the same kind (where ink starts, or where it ends) within
    /// `JOIN_REACH`. An edge with no match is not read: where the candidate
    /// closes a sub-pixel gap under the connection, its ink runs on into the
    /// stroke below and has no bottom edge there.
    fn read(&self, cand: &Shape) -> JoinReading {
        let at = Pt::new(self.x, self.mid);
        let cracked = self.columns.iter().any(|&(x, (top, bottom))| !cand.column(x).iter().any(|c| c.0 < bottom && c.1 > top));
        let ((xa, a), (xb, b)) = (self.columns[0], self.columns[JOIN_COLUMNS.len() - 1]);
        let edges = |x: f32, (top, bottom): (f32, f32)| {
            let column = cand.column(x);
            (matching(column.iter().map(|c| c.0), top), matching(column.iter().map(|c| c.1), bottom))
        };
        let (ca, cb) = (edges(xa, a), edges(xb, b));
        let step = |read: bool, o: (f32, f32), c: (Option<f32>, Option<f32>)| c.0.zip(c.1).filter(|_| read).map(|(c0, c1)| ((c1 - c0) - (o.1 - o.0)).abs());
        let step = [step(self.flat.0, (a.0, b.0), (ca.0, cb.0)), step(self.flat.1, (a.1, b.1), (ca.1, cb.1))].into_iter().flatten().fold(0., f32::max);
        if cracked { JoinReading::Cracked { at } } else { JoinReading::Smooth { at, step } }
    }
}

/// The edge nearest `y` within `JOIN_REACH`.
fn matching(edges: impl Iterator<Item = f32>, y: f32) -> Option<f32> {
    edges.filter(|v| (v - y).abs() <= JOIN_REACH).min_by(|p, q| (p - y).abs().total_cmp(&(q - y).abs()))
}

/// One letter connection as the candidate draws it, in display pixels.
#[derive(Clone, Copy, Debug)]
pub enum JoinReading {
    /// Ink runs across the cut; its edges step this much more than the
    /// original's.
    Smooth { at: Pt, step: f32 },
    /// The pieces leave a gap across the connection: a light line through
    /// the stroke, too thin for the topology check to count.
    Cracked { at: Pt },
}
impl JoinReading {
    pub fn at(&self) -> Pt {
        match *self {
            Self::Smooth { at, .. } | Self::Cracked { at } => at,
        }
    }
    /// The step in px; a crack counts as `FAR`.
    pub fn step(&self) -> f32 {
        match *self {
            Self::Smooth { step, .. } => step,
            Self::Cracked { .. } => FAR,
        }
    }
}

/// A run of original edge points along one contour, `RIPPLE_STEP` apart,
/// and the windows in it that are smooth enough to read.
struct Run {
    points: Vec<(Pt, Pt)>,
    /// Centres of windows whose normals all lie within 45° of the centre's.
    centres: Vec<usize>,
}

/// Runs on letter bodies only. Dots, marks and small openings may ripple:
/// the user reads the bodies' long curves, not those.
fn runs(shape: &Shape) -> Vec<Run> {
    let inks = shape.inks();
    let samples: Vec<Sample> = shape.samples(RIPPLE_STEP).into_iter().filter(|s| inks[s.contour] == Ink::Body).collect();
    let split: Vec<Vec<(Pt, Pt)>> = samples.iter().fold(Vec::<Vec<(Pt, Pt)>>::new(), |mut runs, s| {
        let joins = |r: &Vec<(Pt, Pt)>| r.last().is_some_and(|&(q, _)| (s.p - q).len() <= 1.5 * RIPPLE_STEP);
        match runs.last_mut() {
            Some(r) if joins(r) => r.push((s.p, s.inward)),
            _ => runs.push(vec![(s.p, s.inward)]),
        }
        runs
    });
    split
        .into_iter()
        .map(|points| {
            let centres = (RIPPLE_HALF..points.len().saturating_sub(RIPPLE_HALF))
                .filter(|&i| points[i - RIPPLE_HALF..=i + RIPPLE_HALF].iter().all(|q| q.1.dot(points[i].1) >= 0.707))
                .collect();
            Run { points, centres }
        })
        .collect()
}

/// Precomputed original word: build once, judge many candidates.
pub struct Reference {
    frame: Frame,
    shape: Shape,
    parts: Parts,
    samples: Vec<Sample>,
    strokes: Vec<Stroke>,
    joins: Vec<Join>,
    runs: Vec<Run>,
    inks: Vec<Ink>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Topology {
    Same { parts: u32, holes: u32 },
    Changed { original: (u32, u32), candidate: (u32, u32) },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StrokeReport {
    /// Stroke samples measured on the original.
    pub samples: u32,
    /// Longest run of consecutive failing samples.
    pub run: u32,
    /// Largest width change in px inside that run.
    pub change_px: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Report {
    /// Largest outline distance on letter bodies, both ways, capped at `FAR`.
    pub shift_px: f32,
    /// The same on dots, marks and small openings.
    pub mark_shift_px: f32,
    pub stroke: StrokeReport,
    /// Straight candidate segments where the original bends.
    pub straightened: u32,
    pub topology: Topology,
    /// Largest step across a letter connection beyond the original's, px;
    /// `FAR` for a crack, 0 when the word has no connection.
    pub join_px: f32,
    /// Largest ripple the candidate adds, px (see `Limits::wobble_px`).
    pub wobble_px: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Failure {
    Shift,
    Stroke,
    Straightened,
    Topology,
    Join,
    Wobble,
}

impl Report {
    pub fn failures(&self, l: &Limits) -> Vec<Failure> {
        [
            (self.shift_px > l.shift_for(Ink::Body) || self.mark_shift_px > l.shift_for(Ink::Mark), Failure::Shift),
            (self.stroke.run >= l.stroke_run, Failure::Stroke),
            (self.straightened > 0, Failure::Straightened),
            (matches!(self.topology, Topology::Changed { .. }), Failure::Topology),
            (l.join_px.is_some_and(|j| self.join_px > j), Failure::Join),
            (l.wobble_px.is_some_and(|w| self.wobble_px > w), Failure::Wobble),
        ]
        .into_iter()
        .filter_map(|(f, k)| f.then_some(k))
        .collect()
    }
    pub fn passes(&self, l: &Limits) -> bool {
        self.failures(l).is_empty()
    }
}

/// Gap closing, in subpixels, used to define parts: 1 closes gaps under
/// 0.5 px. Candidates may also be read at 0 (gaps from 0.25 px) or 2 (under
/// 1 px), because raster phase alone moves a gap by up to a subpixel. A real
/// closure (0.5 px gap → under 0.25 px) or opening (under 0.5 px → 1 px or
/// more) still fails.
const GROW: u32 = 1;
const CANDIDATE_GROW: [u32; 3] = [1, 0, 2];

fn label(shape: &mut Shape, mask: &Mask, grow: u32, frame: &Frame) -> Parts {
    let parts = Parts::of(mask, grow);
    label_edges(shape, &parts, frame.w, frame.h);
    parts
}

impl Reference {
    pub fn new(original: &Outline, scale: Scale) -> Option<Self> {
        let frame = Frame::around(original, scale)?;
        let mut shape = Shape::new(original, &frame);
        let parts = label(&mut shape, &Mask::of(original, &frame), GROW, &frame);
        let joins = cut::seams(original, scale.0, &cut::SETTINGS)
            .into_iter()
            .filter_map(|s| {
                let (top, bottom) = (frame.px(Pt::new(s.x, s.y0)), frame.px(Pt::new(s.x, s.y1)));
                let mid = (top.y + bottom.y) / 2.;
                let columns: Vec<_> = JOIN_COLUMNS.iter().map(|dx| Some((top.x + dx, around(&shape.column(top.x + dx), mid)?))).collect::<Option<_>>()?;
                let n = (JOIN_FLAT / JOIN_FLAT_STEP) as i32;
                let wide: Option<Vec<(f32, f32)>> = (-n..=n).map(|k| around(&shape.column(top.x + k as f32 * JOIN_FLAT_STEP), mid)).collect();
                let flat = wide.map_or((false, false), |w| {
                    let rise = |edge: fn(&(f32, f32)) -> f32| w.windows(2).all(|p| (edge(&p[1]) - edge(&p[0])).abs() <= JOIN_FLAT_STEP);
                    (rise(|i| i.0), rise(|i| i.1))
                });
                let columns = columns.try_into().ok()?;
                Some(Join { x: top.x, mid, columns, flat })
            })
            .collect();
        Some(Self {
            inks: shape.inks(),
            runs: runs(&shape),
            joins,
            frame,
            samples: shape.samples(STEP),
            strokes: shape.strokes(STROKE_STEP, FACING),
            shape,
            parts,
        })
    }

    pub fn judge(&self, candidate: &Outline, limits: &Limits) -> Report {
        self.judge_spots(candidate, limits).0
    }

    /// The report plus where the candidate fails, in display pixels, so a
    /// fitter can tighten only there.
    pub fn judge_spots(&self, candidate: &Outline, limits: &Limits) -> (Report, Vec<Spot>) {
        let mask = Mask::of(candidate, &self.frame);
        let mut shape = Shape::new(candidate, &self.frame);
        let samples = shape.samples(STEP);
        let mine = (self.parts.ink.count(), self.parts.holes.count());
        // The first reading that pairs everything wins; `shape` keeps that
        // reading's labels for the distance checks below.
        let ink = CANDIDATE_GROW.iter().find_map(|&grow| {
            let parts = label(&mut shape, &mask, grow, &self.frame);
            let theirs = (parts.ink.count(), parts.holes.count());
            let (a, b) = ((&self.shape, self.samples.as_slice()), (&shape, samples.as_slice()));
            pair(a, b, (mine.1, theirs.1), |e| e.hole)?;
            Some((pair(a, b, (mine.0, theirs.0), |e| e.part)?, theirs.0))
        });
        let topology = match ink {
            Some(_) => Topology::Same { parts: mine.0, holes: mine.1 },
            None => {
                // Report the default reading; pairing parts is then moot.
                let parts = label(&mut shape, &mask, GROW, &self.frame);
                Topology::Changed { original: mine, candidate: (parts.ink.count(), parts.holes.count()) }
            }
        };

        // Each side is measured against the paired part on the other side,
        // so a dot cannot pass by sitting near some other letter. Without a
        // pairing (topology already failed) any part counts.
        let (fw, back) = match &ink {
            Some((fw, n)) => {
                let mut b = vec![0; *n as usize + 1];
                fw.iter().enumerate().skip(1).for_each(|(a, &c)| b[c as usize] = a as u32);
                (fw.clone(), b)
            }
            None => (Vec::new(), Vec::new()),
        };
        let map = |m: &[u32], k: u32| m.get(k as usize).copied().unwrap_or(0);
        let far = |d: Option<(f32, Pt)>| d.map_or(FAR, |(d, _)| d);
        let part = |sh: &Shape, s: &Sample| sh.edges[s.edge as usize].part;
        let inks = shape.inks();
        let distances: Vec<(Pt, Ink, f32)> = self
            .samples
            .iter()
            .map(|s| (s.p, self.inks[s.contour], far(shape.nearest(s.p, map(&fw, part(&self.shape, s))))))
            .chain(samples.iter().map(|s| (s.p, inks[s.contour], far(self.shape.nearest(s.p, map(&back, part(&shape, s)))))))
            .collect();
        let widest = |ink: Ink| distances.iter().filter(|d| d.1 == ink).map(|d| d.2).fold(0f32, f32::max);
        let mut spots: Vec<Spot> = distances.iter().filter(|d| d.2 > limits.shift_for(d.1)).map(|d| Spot { at: d.0, radius: 3. }).collect();
        let (stroke, stroke_spots) = self.strokes(&shape, limits);
        spots.extend(stroke_spots);
        let flat = self.straight_spans_in(candidate, &shape, limits);
        spots.extend(flat.iter().map(|&(a, b, _)| Spot { at: (a + b) * 0.5, radius: (b - a).len() / 2. + 2. }));
        let joins: Vec<JoinReading> = self.joins.iter().map(|j| j.read(&shape)).collect();
        if let Some(limit) = limits.join_px {
            spots.extend(joins.iter().filter(|j| j.step() > limit).map(|j| Spot { at: j.at(), radius: 3. }));
        }
        let ripples = self.ripples(&shape);
        if let Some(limit) = limits.wobble_px {
            spots.extend(ripples.iter().filter(|r| r.1 > limit).map(|&(at, _)| Spot { at, radius: 2. }));
        }
        (
            Report {
                wobble_px: ripples.iter().map(|r| r.1).fold(0., f32::max),
                shift_px: widest(Ink::Body),
                mark_shift_px: widest(Ink::Mark),
                stroke,
                straightened: flat.len() as u32,
                topology,
                join_px: joins.iter().map(JoinReading::step).fold(0., f32::max),
            },
            spots,
        )
    }

    /// Each readable window's centre and the ripple the candidate adds there:
    /// how much farther the candidate's edge strays from a smooth curve
    /// (a parabola) across the window than the original's does. Smoothing
    /// the original's own jags adds nothing.
    fn ripples(&self, cand: &Shape) -> Vec<(Pt, f32)> {
        self.runs
            .iter()
            .flat_map(|run| {
                let offsets: Vec<Option<f32>> = run
                    .points
                    .iter()
                    .map(|&(p, n)| {
                        // Only edges where ink starts along the normal, as it
                        // does at the original point: across a thin stroke the
                        // far side is nearer than a moved near side.
                        let entry = |t: f32| cand.inked(p + n * (t + 0.02)) && !cand.inked(p + n * (t - 0.02));
                        cand.crossings(p, n, -RIPPLE_REACH, RIPPLE_REACH).into_iter().map(|c| c.0).filter(|&t| entry(t)).min_by(|a, b| a.abs().total_cmp(&b.abs()))
                    })
                    .collect();
                run.centres.iter().filter_map(move |&i| {
                    let (c, n) = run.points[i];
                    let t = n.perp();
                    // Both edges in the centre's frame: along the edge, across it.
                    let local = |q: Pt| ((q - c).dot(t), (q - c).dot(n));
                    let range = i - RIPPLE_HALF..=i + RIPPLE_HALF;
                    let original: Vec<(f32, f32)> = run.points[range.clone()].iter().map(|&(p, _)| local(p)).collect();
                    let candidate: Vec<(f32, f32)> = range.map(|k| offsets[k].map(|d| local(run.points[k].0 + run.points[k].1 * d))).collect::<Option<_>>()?;
                    Some((c, (quad_residual(&candidate) - quad_residual(&original)).max(0.)))
                })
            })
            .collect()
    }

    /// Every letter connection as the candidate draws it. For diagnostics.
    pub fn joins(&self, candidate: &Outline) -> Vec<JoinReading> {
        let shape = Shape::new(candidate, &self.frame);
        self.joins.iter().map(|j| j.read(&shape)).collect()
    }

    /// Thinnest stroke of the original, px.
    pub fn thinnest(&self) -> Option<f32> {
        self.strokes.iter().map(|s| s.width).min_by(f32::total_cmp)
    }
    pub fn frame(&self) -> &Frame {
        &self.frame
    }
    /// Whether the original has ink at a display-pixel point.
    pub fn inked(&self, p: Pt) -> bool {
        self.shape.inked(p)
    }
    /// The original's stroke width at boundary point `p` (display pixels)
    /// along inward normal `n`, when the far side faces back.
    pub fn width(&self, p: Pt, n: Pt) -> Option<f32> {
        self.shape.width(p, n)
    }

    /// Why pairing failed, for diagnostics: each side's region votes.
    pub fn explain(&self, candidate: &Outline) -> String {
        let mask = Mask::of(candidate, &self.frame);
        let mut shape = Shape::new(candidate, &self.frame);
        let samples = shape.samples(STEP);
        let mut out = format!(
            "original parts {} holes {} areas {:?} / {:?}\n",
            self.parts.ink.count(),
            self.parts.holes.count(),
            self.parts.ink.area,
            self.parts.holes.area
        );
        for grow in CANDIDATE_GROW {
            let parts = label(&mut shape, &mask, grow, &self.frame);
            let count = |sh: &Shape, ss: &[Sample], key: fn(&Edge) -> u32| {
                let mut m = std::collections::BTreeMap::<u32, u32>::new();
                ss.iter().for_each(|s| *m.entry(key(&sh.edges[s.edge as usize])).or_default() += 1);
                m
            };
            out += &format!(
                "grow {grow}: parts {} holes {} areas {:?} / {:?}\n  orig hole samples {:?}\n  cand hole samples {:?}\n",
                parts.ink.count(),
                parts.holes.count(),
                parts.ink.area,
                parts.holes.area,
                count(&self.shape, &self.samples, |e| e.hole),
                count(&shape, &samples, |e| e.hole),
            );
        }
        out
    }

    /// Every original stroke sample needs a candidate stroke of matching
    /// width within the shift limit, facing the same way. Widths are each
    /// measured on their own shape, so moving a word changes nothing.
    fn strokes(&self, cand: &Shape, limits: &Limits) -> (StrokeReport, Vec<Spot>) {
        const NEAR: f32 = 1.;
        // The original decides where strokes are; the candidate only has to
        // show a width there. Its far side may tilt past the original's
        // facing limit without the stroke ceasing to exist.
        let theirs = cand.strokes(0.5, CANDIDATE_FACING);
        let (gw, gh) = (cand.gw * 2, cand.gh * 2);
        let mut grid = vec![Vec::<u32>::new(); gw * gh];
        for (i, s) in theirs.iter().enumerate() {
            let (x, y) = ((s.p.x / NEAR).floor(), (s.p.y / NEAR).floor());
            if x >= 0. && y >= 0. && (x as usize) < gw && (y as usize) < gh {
                grid[y as usize * gw + x as usize].push(i as u32);
            }
        }
        let fails = self.strokes.iter().map(|s| {
            let reach = limits.shift_for(self.inks[s.contour]) + 0.3;
            let r = (reach / NEAR).ceil() as isize;
            let (cx, cy) = ((s.p.x / NEAR).floor() as isize, (s.p.y / NEAR).floor() as isize);
            let best = (cy - r..=cy + r)
                .flat_map(|y| (cx - r..=cx + r).map(move |x| (x, y)))
                .filter(|&(x, y)| x >= 0 && y >= 0 && (x as usize) < gw && (y as usize) < gh)
                .flat_map(|(x, y)| grid[y as usize * gw + x as usize].iter())
                .map(|&i| theirs[i as usize])
                .filter(|t| (t.p - s.p).len() <= reach && t.inward.dot(s.inward) >= 0.8)
                .map(|t| (t.width - s.width).abs())
                .fold(f32::INFINITY, f32::min);
            let limit = (limits.stroke_rel * s.width).max(limits.stroke_abs_px);
            (s.contour, (best > limit).then_some(best.min(FAR)), s)
        });
        let mut run = (0u32, 0f32, usize::MAX);
        let mut worst = (0u32, 0f32);
        let mut spots = Vec::new();
        for (contour, fail, s) in fails {
            if fail.is_some() {
                // Both sides of the stroke may be at fault.
                spots.push(Spot { at: s.p + s.inward * (s.width / 2.), radius: s.width / 2. + 2. });
            }
            run = match fail {
                Some(c) if contour == run.2 => (run.0 + 1, run.1.max(c), contour),
                Some(c) => (1, c, contour),
                None => (0, 0., contour),
            };
            if run.0 > worst.0 {
                worst = (run.0, run.1);
            }
        }
        (
            StrokeReport {
                samples: self.strokes.len() as u32,
                run: worst.0,
                change_px: worst.1,
            },
            spots,
        )
    }

    /// Straight candidate segments over original curves. Only the segment's
    /// interior is checked, trimmed by the shift limit, so sliding a straight
    /// segment along itself onto a neighbouring curve does not count. The
    /// original under it is fitted with a line, so a slight tilt does not
    /// count either; what remains is bend.
    /// Straight candidate segments over original bends, as (start, end,
    /// residual) in display pixels. For diagnostics.
    pub fn straight_spans(&self, candidate: &Outline, limits: &Limits) -> Vec<(Pt, Pt, f32)> {
        self.straight_spans_in(candidate, &Shape::new(candidate, &self.frame), limits)
    }
    fn straight_spans_in(&self, candidate: &Outline, shape: &Shape, limits: &Limits) -> Vec<(Pt, Pt, f32)> {
        let f = &self.frame;
        // An edge with ink on both sides along its length (where two pieces
        // overlap) is not drawn, so it cannot flatten anything.
        let hidden = |a: Pt, b: Pt| {
            let n = (b - a).unit().map_or(Pt::default(), |t| t.perp() * 0.1);
            [0.25, 0.5, 0.75].iter().all(|&t| {
                let p = a + (b - a) * t;
                shape.inked(p + n) && shape.inked(p - n)
            })
        };
        candidate
            .0
            .iter()
            .flat_map(|c| c.pieces())
            .filter_map(|(a, seg)| {
                let (a, b) = (f.px(a), f.px(seg.end()));
                let chord = b - a;
                let len = chord.len();
                let t = chord.unit()?;
                // A quadratic bulges half its control's distance from the chord.
                let bulge = match seg {
                    Seg::Line(_) => 0.,
                    Seg::Quad(k, _) => t.cross(f.px(k) - a).abs() / 2.,
                };
                // Read at the strict shift whatever the limit: a wider search
                // finds the far side of a nearby stroke and reports a bend
                // that is not there, so a looser limit could fail what a
                // stricter one passes.
                let trim = limits.shift_px.min(LIMITS.shift_px);
                if len < FLAT_LEN || bulge > 0.05 || len - 2. * trim < 1. || hidden(a, b) {
                    return None;
                }
                // Same direction, not just parallel: the far side of a thin
                // stroke runs the other way and must not read as this edge.
                let parallel = |e: &Edge| (e.b - e.a).unit().is_some_and(|u| u.dot(t) > 0.87);
                let along: Vec<f32> = (0..)
                    .map(|i| trim + i as f32 * 0.25)
                    .take_while(|&s| s <= len - trim)
                    .collect();
                // Read the whole segment off one original contour: the one
                // nearest along most of it. Mixing contours turns the gap
                // between two parallel edges into a fake bend.
                let mut votes = HashMap::<u32, u32>::new();
                for &s in &along {
                    if let Some(e) = self.shape.nearest_edge(a + t * s, parallel) {
                        *votes.entry(e.contour).or_default() += 1;
                    }
                }
                let (contour, _) = votes.into_iter().max_by_key(|&(c, v)| (v, c))?;
                // Follow one edge: start from the offset most samples agree
                // on, then at each step take the crossing nearest the previous
                // one. A fold in the original outline (a tracing artifact that
                // runs back over itself) is then not mixed in.
                let reach = trim + 0.5;
                let n = t.perp();
                let options: Vec<(f32, Vec<f32>)> = along
                    .iter()
                    .map(|&s| {
                        let us = self
                            .shape
                            .crossings(a + t * s, n, -reach, reach)
                            .into_iter()
                            .filter(|&(_, _, i)| {
                                let e = &self.shape.edges[i];
                                e.contour == contour && parallel(e)
                            })
                            .map(|(u, _, _)| u)
                            .collect();
                        (s, us)
                    })
                    .collect();
                let support = |u: f32| {
                    options.iter().filter(|(_, us)| us.iter().any(|v| (v - u).abs() < 0.15)).count()
                };
                let seed = options
                    .iter()
                    .flat_map(|(_, us)| us.iter().copied())
                    .max_by_key(|&u| support(u))?;
                let pts: Vec<(f32, f32)> = options
                    .iter()
                    .scan(seed, |prev, (s, us)| {
                        let near = us
                            .iter()
                            .copied()
                            .min_by(|x, y| (x - *prev).abs().total_cmp(&(y - *prev).abs()));
                        if let Some(u) = near {
                            *prev = u;
                        }
                        Some(near.map(|u| (*s, u)))
                    })
                    .flatten()
                    .collect();
                let r = line_residual(&pts);
                (pts.len() >= 5 && r > limits.bend_px / 2.).then_some((a, b, r))
            })
            .collect()
    }
}

/// Largest distance from the least-squares parabola y = a + bx + cx²
/// through the points; 0 when they are too few or degenerate.
fn quad_residual(pts: &[(f32, f32)]) -> f32 {
    // Normal equations in f64: sums of x^k for k ≤ 4 and of x^k·y for k ≤ 2.
    let sx = |k: i32| pts.iter().map(|&(x, _)| f64::from(x).powi(k)).sum::<f64>();
    let sxy = |k: i32| pts.iter().map(|&(x, y)| f64::from(x).powi(k) * f64::from(y)).sum::<f64>();
    let m = [[sx(0), sx(1), sx(2)], [sx(1), sx(2), sx(3)], [sx(2), sx(3), sx(4)]];
    let v = [sxy(0), sxy(1), sxy(2)];
    let det = |m: [[f64; 3]; 3]| {
        m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1]) - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0]) + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0])
    };
    let d = det(m);
    if pts.len() < 3 || d.abs() < 1e-9 {
        return 0.;
    }
    // Cramer's rule: column j replaced by v.
    let coef = |j: usize| det(std::array::from_fn(|r| std::array::from_fn(|c| if c == j { v[r] } else { m[r][c] }))) / d;
    let (a, b, c) = (coef(0), coef(1), coef(2));
    pts.iter().map(|&(x, y)| (f64::from(y) - a - b * f64::from(x) - c * f64::from(x).powi(2)).abs() as f32).fold(0., f32::max)
}

/// Largest distance from a least-squares line through the points. A bend of
/// height h across the span leaves at least h/2.
fn line_residual(pts: &[(f32, f32)]) -> f32 {
    let n = pts.len() as f32;
    let (sx, sy) = pts.iter().fold((0., 0.), |(a, b), &(x, y)| (a + x, b + y));
    let (mx, my) = (sx / n, sy / n);
    let (sxy, sxx) = pts
        .iter()
        .fold((0., 0.), |(a, b), &(x, y)| (a + (x - mx) * (y - my), b + (x - mx) * (x - mx)));
    let slope = if sxx > 0. { sxy / sxx } else { 0. };
    pts.iter()
        .map(|&(x, y)| (y - my - slope * (x - mx)).abs())
        .fold(0., f32::max)
}
