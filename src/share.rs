//! A library of shapes stored once and placed by id and position. Two
//! levels: whole words, grouped only with other occurrences of the same
//! text, and pieces (an outer contour with its openings, so an opening
//! always moves with its letter) of any size, grouped across the book.
//! Nothing is scaled: a use is the library shape moved by whole grid steps,
//! and every token that uses one is judged against its original afterwards.
//!
//! Items are grouped by their original outlines, not their fits, so a reuse
//! does not stack one fit's error on another's. Each group stores a tighter
//! fit of its most central member, made once.

use crate::archive::{BASE, Entry, Step, Use};
use crate::grid::{GridPt, Stored, StoredContour};
use crate::outline::{Outline, Pt};
use crate::piece;
use rayon::prelude::*;
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    /// A whole token, grouped with occurrences of the same text.
    Word,
    /// One piece of a token, grouped with pieces of any token.
    Piece,
}

#[derive(Clone, Copy, Debug)]
pub struct Settings {
    /// Pieces whose larger side is at most this, px, may be shared.
    pub max_px: f32,
    /// Largest distance from a group's centre to a member, px, both ways
    /// (Hausdorff), after moving one onto the other.
    pub near_px: f32,
    /// The same for dots and marks (pieces under `cut::SETTINGS.min_body_px`).
    pub mark_near_px: f32,
    /// Largest mean stroke width change within a group: this fraction or
    /// `width_abs_px`, whichever is larger.
    pub width_rel: f32,
    pub width_abs_px: f32,
    /// The grid shapes are placed on.
    pub step: Step,
}

/// A token that may use the library: its original outline (contour `i`
/// fitted as stored contour `i`), page scale and, for words, its text.
pub struct Input<'a> {
    pub original: &'a Outline,
    pub scale: f32,
    /// Tokens group as words only with tokens of the same key.
    pub key: &'a str,
    /// Contours already placed from the library: the word level skips the
    /// token, the piece level skips pieces holding any of them.
    pub covered: Vec<usize>,
}

/// Sample points of an item in coarse grid steps with a uniform grid over
/// them for nearest-point queries.
struct Cloud {
    pts: Vec<Pt>,
    lo: Pt,
    cell: f32,
    w: usize,
    h: usize,
    /// Point indices by cell, as offsets into `index`.
    starts: Vec<u32>,
    index: Vec<u32>,
}
impl Cloud {
    fn new(pts: Vec<Pt>, cell: f32) -> Self {
        let lo = pts.iter().fold(Pt::new(f32::MAX, f32::MAX), |a, q| Pt::new(a.x.min(q.x), a.y.min(q.y)));
        let hi = pts.iter().fold(Pt::new(f32::MIN, f32::MIN), |a, q| Pt::new(a.x.max(q.x), a.y.max(q.y)));
        let (w, h) = (((hi.x - lo.x) / cell) as usize + 1, ((hi.y - lo.y) / cell) as usize + 1);
        let at = |q: &Pt| ((q.y - lo.y) / cell) as usize * w + ((q.x - lo.x) / cell) as usize;
        let counts = pts.iter().fold(vec![0u32; w * h + 1], |mut c, q| {
            c[at(q) + 1] += 1;
            c
        });
        let starts: Vec<u32> = counts.iter().scan(0, |s, &c| {
            *s += c;
            Some(*s)
        }).collect();
        let mut order: Vec<u32> = (0..pts.len() as u32).collect();
        order.sort_by_key(|&i| at(&pts[i as usize]));
        Self { lo, cell, w, h, starts, index: order, pts }
    }
    /// Distance from `q` to the nearest point, or infinity when none lies
    /// within one cell.
    fn nearest(&self, q: Pt) -> f32 {
        let (cx, cy) = (((q.x - self.lo.x) / self.cell).floor() as isize, ((q.y - self.lo.y) / self.cell).floor() as isize);
        (cy - 1..=cy + 1)
            .flat_map(|y| (cx - 1..=cx + 1).map(move |x| (x, y)))
            .filter(|&(x, y)| x >= 0 && y >= 0 && (x as usize) < self.w && (y as usize) < self.h)
            .flat_map(|(x, y)| {
                let c = y as usize * self.w + x as usize;
                self.index[self.starts[c] as usize..self.starts[c + 1] as usize].iter()
            })
            .map(|&i| (self.pts[i as usize] - q).len())
            .fold(f32::INFINITY, f32::min)
    }
    /// Largest distance from a point of `self` moved by `shift` to `other`,
    /// or None once it exceeds `bound`.
    fn reach(&self, other: &Cloud, shift: Pt, bound: f32) -> Option<f32> {
        self.pts.iter().try_fold(0f32, |m, &p| {
            let d = other.nearest(p + shift);
            (d <= bound).then_some(m.max(d))
        })
    }
}

/// One shareable item of one token, measured in coarse grid steps.
struct Item<'a> {
    token: usize,
    contours: Vec<usize>,
    key: &'a str,
    cloud: Cloud,
    centroid: Pt,
    lo: Pt,
    hi: Pt,
    /// Mean stroke width, px: twice the area over the perimeter.
    width: f32,
}

fn item<'a>(token: usize, t: &Input<'a>, contours: Vec<usize>, key: &'a str, cell: f32) -> Option<Item<'a>> {
    // Font units to coarse grid steps; samples every quarter of a cell.
    let k = t.scale / BASE;
    let o = Outline(contours.iter().map(|&c| t.original.0[c].clone()).collect());
    let rings = o.flatten(k, 0.1);
    let spacing = (cell / 4.).min(1. / BASE);
    let samples: Vec<Pt> = rings
        .iter()
        .flat_map(|line| {
            line.windows(2)
                .flat_map(|ab| {
                    let n = ((ab[1] - ab[0]).len() / spacing).ceil().max(1.) as usize;
                    (0..n).map(move |i| ab[0] + (ab[1] - ab[0]) * (i as f32 / n as f32))
                })
                .collect::<Vec<_>>()
        })
        .collect();
    if samples.is_empty() {
        return None;
    }
    let area: f32 = rings.iter().map(|r| r.windows(2).map(|ab| ab[0].cross(ab[1])).sum::<f32>() / 2.).sum::<f32>().abs();
    let perimeter: f32 = rings.iter().map(|r| r.windows(2).map(|ab| (ab[1] - ab[0]).len()).sum::<f32>()).sum();
    let centroid = samples.iter().fold(Pt::default(), |a, &q| a + q) * (1. / samples.len() as f32);
    let cloud = Cloud::new(samples, cell);
    let (lo, hi) = cloud.pts.iter().fold((Pt::new(f32::MAX, f32::MAX), Pt::new(f32::MIN, f32::MIN)), |(a, b), q| {
        (Pt::new(a.x.min(q.x), a.y.min(q.y)), Pt::new(b.x.max(q.x), b.y.max(q.y)))
    });
    Some(Item { token, contours, key, cloud, centroid, lo, hi, width: 2. * area / perimeter.max(1e-6) * BASE })
}

fn items<'a>(token: usize, t: &Input<'a>, level: Level, s: &Settings, cell: f32) -> Vec<Item<'a>> {
    match level {
        Level::Word if t.covered.is_empty() => item(token, t, (0..t.original.0.len()).collect(), t.key, cell).into_iter().collect(),
        Level::Word => Vec::new(),
        Level::Piece => piece::pieces(t.original)
            .into_iter()
            .filter(|p| p.contours.iter().all(|c| !t.covered.contains(c)))
            .filter(|p| {
                p.outline(t.original).bounds().is_some_and(|b| b.width().max(b.height()) * t.scale <= s.max_px)
            })
            .filter_map(|p| item(token, t, p.contours, "", cell))
            .collect(),
    }
}

/// Nearest point on the placement grid to `p`, in coarse steps.
fn snapped(p: Pt, step: Step) -> GridPt {
    let s = step.get() as f32;
    let on = |v: f32| ((v / s).round() * s) as i32;
    GridPt { x: on(p.x), y: on(p.y) }
}

/// Bucket of an item by key, contour count and size, `cell` steps per
/// bucket side; two items within `near` < `cell` are in neighbouring buckets.
type Bucket<'a> = (&'a str, usize, i32, i32);
fn bucket<'a>(it: &Item<'a>, cell: f32) -> Bucket<'a> {
    let size = it.hi - it.lo;
    (it.key, it.contours.len(), (size.x / cell).floor() as i32, (size.y / cell).floor() as i32)
}

/// Leader clustering state: each group's leading item, leaders by bucket,
/// and every item's group with its offset from the leader.
#[derive(Default)]
struct Groups<'a> {
    leaders: Vec<usize>,
    by_bucket: HashMap<Bucket<'a>, Vec<usize>>,
    members: Vec<(usize, GridPt)>,
}
impl<'a> Groups<'a> {
    /// Item `i` joins group `found` at its offset, or leads a new group.
    fn add(mut self, i: usize, b: Bucket<'a>, found: Option<(usize, GridPt)>) -> Self {
        let (l, shift) = found.unwrap_or_else(|| {
            let l = self.leaders.len();
            self.leaders.push(i);
            self.by_bucket.entry(b).or_default().push(l);
            (l, GridPt::default())
        });
        self.members.push((l, shift));
        self
    }
}

/// Sample size for picking a group's centre: candidates, and members each
/// candidate is scored on.
const CANDIDATES: usize = 16;
const SCORED: usize = 32;

/// Up to `n` of `xs`, evenly spaced, so the choice is deterministic.
fn spread(xs: &[usize], n: usize) -> Vec<usize> {
    if xs.len() <= n { xs.to_vec() } else { (0..n).map(|k| xs[k * xs.len() / n]).collect() }
}

/// Distance from item `a` to item `b`, both ways, when within `bound` and
/// of matching stroke width; with the grid offset that moves `a` onto `b`.
fn distance(a: &Item, b: &Item, bound: f32, s: &Settings) -> Option<(f32, GridPt)> {
    let width_ok = (a.width - b.width).abs() <= (s.width_rel * a.width.max(b.width)).max(s.width_abs_px);
    let shift = snapped(b.centroid - a.centroid, s.step);
    let d = shift.font(1.);
    let (lo, hi) = (a.lo + d - b.lo, a.hi + d - b.hi);
    let boxed = [lo.x, lo.y, hi.x, hi.y].iter().all(|v| v.abs() <= bound);
    if !boxed || !width_ok {
        return None;
    }
    let there = b.cloud.reach(&a.cloud, d * -1., bound)?;
    let back = a.cloud.reach(&b.cloud, d, bound)?;
    Some((there.max(back), shift))
}

/// A gathered group's centre: the sampled member that has the most sampled
/// members within `near`, then the smallest largest distance to them, then
/// the earliest; and the members within `near` of it with their offsets
/// from it. The distance tie-break matters: the first member already
/// reaches every member it gathered.
fn centre(all: &[Item], group: &[usize], near: f32, s: &Settings) -> (usize, Vec<(usize, GridPt)>) {
    let scored = spread(group, SCORED);
    let score = |c: usize| {
        let ds: Vec<f32> = scored.iter().filter_map(|&m| distance(&all[c], &all[m], near, s).map(|d| d.0)).collect();
        (ds.len(), ds.into_iter().fold(0f32, f32::max))
    };
    let best = spread(group, CANDIDATES)
        .into_iter()
        .map(|c| (score(c), c))
        .max_by(|((n, d), c), ((m, e), k)| n.cmp(m).then(e.total_cmp(d)).then(k.cmp(c)));
    let c = best.map_or(group[0], |(_, c)| c);
    (c, group.iter().filter_map(|&m| distance(&all[c], &all[m], near, s).map(|(_, shift)| (m, shift))).collect())
}

/// A gathered group split around centres: the first centre and its members
/// as `centre` picks them, then the same over the members left, until
/// fewer than two are left or a centre keeps only itself.
fn centres(all: &[Item], group: &[usize], near: f32, s: &Settings) -> Vec<(usize, Vec<(usize, GridPt)>)> {
    if group.len() < 2 {
        return Vec::new();
    }
    let (c, ms) = centre(all, group, near, s);
    if ms.len() < 2 {
        return Vec::new();
    }
    let taken: std::collections::HashSet<usize> = ms.iter().map(|m| m.0).collect();
    let left: Vec<usize> = group.iter().copied().filter(|g| !taken.contains(g)).collect();
    std::iter::once((c, ms)).chain(centres(all, &left, near, s)).collect()
}

/// Library shapes and, per token, the contours each use replaces.
pub struct Proposal {
    pub library: Vec<Entry>,
    pub uses: Vec<Vec<(Vec<usize>, Use)>>,
}

/// Groups items by leader clustering, then centres each group: an item
/// joins the nearest earlier leader of the same key and contour count whose
/// outline lies within `near_px` both ways after aligning centroids on
/// the placement grid, and whose mean stroke width matches; otherwise it
/// leads a new group. Each group then splits around central members: each
/// stores one and keeps the members within `near_px` of it. Groups of one
/// are dropped. `tight(token, contours)` fits a centre's item, in
/// coarse grid steps from the token's origin. `inputs[i]` is None for
/// tokens that may not use the library.
pub fn propose(
    inputs: &[Option<Input>],
    level: Level,
    s: &Settings,
    tight: impl Fn(usize, &[usize]) -> Vec<StoredContour> + Sync,
) -> Proposal {
    let (near, mark_near) = (s.near_px / BASE, s.mark_near_px / BASE);
    let near_of = |it: &Item| {
        let size = it.hi - it.lo;
        if size.x.max(size.y) * BASE >= crate::cut::SETTINGS.min_body_px { near } else { mark_near }
    };
    // Buckets and query cells a little larger than either `near`, so the
    // 3×3 neighbourhood holds every point within it.
    let cell = near.max(mark_near).max(1.) * 1.01;
    let all: Vec<Item> = inputs
        .par_iter()
        .enumerate()
        .flat_map_iter(|(i, t)| t.as_ref().map(|t| items(i, t, level, s, cell)).into_iter().flatten())
        .collect();
    let groups = all.iter().enumerate().fold(Groups::default(), |g, (i, p)| {
        let b = bucket(p, cell);
        let keys = (-1..=1).flat_map(|dw| (-1..=1).map(move |dh| (b.0, b.1, b.2 + dw, b.3 + dh)));
        let candidates: Vec<usize> = keys.flat_map(|k| g.by_bucket.get(&k).into_iter().flatten().copied()).collect();
        let found = candidates
            .par_iter()
            .filter_map(|&l| distance(&all[g.leaders[l]], p, near_of(p), s).map(|(d, shift)| (d, l, shift)))
            .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)))
            .map(|(_, l, shift)| (l, shift));
        g.add(i, b, found)
    });
    let Groups { leaders, members, .. } = groups;
    let gathered = members.iter().enumerate().fold(vec![Vec::new(); leaders.len()], |mut g, (i, m)| {
        g[m.0].push(i);
        g
    });
    let centred: Vec<(usize, Vec<(usize, GridPt)>)> = gathered.par_iter().flat_map_iter(|g| centres(&all, g, near_of(&all[g[0]]), s)).collect();
    // A shape's anchor is its centre's centroid on the placement grid.
    let anchor = |c: usize| snapped(all[c].centroid, s.step);
    // Each centre's fit, from its anchor.
    let mut kept: Vec<(Entry, Vec<(usize, GridPt)>)> = centred
        .into_par_iter()
        .filter(|g| g.1.len() >= 2)
        .map(|(c, ms)| {
            let contours = tight(all[c].token, &all[c].contours)
                .into_iter()
                .map(|k| k.into_iter().map(|st| Stored { at: st.at - anchor(c), kind: st.kind }).collect())
                .collect();
            (Entry { anchor: anchor(c), contours }, ms)
        })
        .collect();
    // Most used first, so frequent shapes get the shortest ids; the sort is
    // stable, so ties keep group order.
    kept.sort_by_key(|g| std::cmp::Reverse(g.1.len()));
    let uses = kept
        .iter()
        .enumerate()
        .flat_map(|(id, (e, ms))| ms.iter().map(move |&(i, shift)| (i, Use { id: id as u32, at: e.anchor + shift })))
        .fold(vec![Vec::new(); inputs.len()], |mut out, (i, u)| {
            out[all[i].token].push((all[i].contours.clone(), u));
            out
        });
    let library = kept.into_iter().map(|g| g.0).collect();
    Proposal { library, uses }
}
