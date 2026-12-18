//! A library of small shapes (dots, marks, small letters) stored once and
//! placed by id and position. Shapes are pieces: an outer contour with its
//! openings, so an opening always moves with its letter. Nothing is scaled;
//! a piece only reuses another piece's contours, moved by whole grid steps,
//! and every token that does is judged against its original afterwards.
//!
//! Pieces are grouped by their original outlines, not their fits, so a
//! reuse does not stack one fit's error on another's. The shared contours
//! are a tighter fit of the group's leader, made once.

use crate::archive::{BASE, Use};
use crate::grid::{GridPt, Stored, StoredContour};
use crate::outline::{Outline, Pt};
use crate::piece;
use std::collections::HashMap;

#[derive(Clone, Copy, Debug)]
pub struct Settings {
    /// Pieces whose larger side is at most this, px, may be shared.
    pub max_px: f32,
    /// Largest distance between two original pieces in one group, px.
    pub near_px: f32,
}
pub const SETTINGS: Settings = Settings { max_px: 24., near_px: 0.5 };

/// A token that may use the library: its original outline (contour `i`
/// fitted as stored contour `i`) and its page scale.
pub struct Input<'a> {
    pub original: &'a Outline,
    pub scale: f32,
}

/// One small piece of one token, measured in coarse grid steps.
struct Small {
    token: usize,
    contours: Vec<usize>,
    centroid: Pt,
    samples: Vec<Pt>,
    /// Sample bounds: two pieces within d of each other have bounds within
    /// d on every side, a cheap test before the full one.
    lo: Pt,
    hi: Pt,
    key: (usize, i32, i32),
}

fn small_pieces(token: usize, t: &Input, s: &Settings) -> Vec<Small> {
    // Font units to coarse grid steps.
    let k = t.scale / BASE;
    let per_px = 1. / BASE;
    piece::pieces(t.original)
        .into_iter()
        .filter_map(|p| {
            let o = p.outline(t.original);
            let b = o.bounds()?;
            let (w, h) = (b.width() * k, b.height() * k);
            (w.max(h) <= s.max_px * per_px).then_some(())?;
            let samples: Vec<Pt> = o
                .flatten(k, 0.1)
                .into_iter()
                .flat_map(|line| {
                    line.windows(2)
                        .flat_map(|ab| {
                            let n = (ab[1] - ab[0]).len().ceil().max(1.) as usize;
                            (0..n).map(move |i| ab[0] + (ab[1] - ab[0]) * (i as f32 / n as f32))
                        })
                        .collect::<Vec<_>>()
                })
                .collect();
            let centroid = samples.iter().fold(Pt::default(), |a, &q| a + q) * (1. / samples.len().max(1) as f32);
            let lo = samples.iter().fold(Pt::new(f32::MAX, f32::MAX), |a, q| Pt::new(a.x.min(q.x), a.y.min(q.y)));
            let hi = samples.iter().fold(Pt::new(f32::MIN, f32::MIN), |a, q| Pt::new(a.x.max(q.x), a.y.max(q.y)));
            Some(Small {
                lo,
                hi,
                token,
                key: (p.contours.len(), (w / per_px).round() as i32, (h / per_px).round() as i32),
                contours: p.contours,
                centroid,
                samples,
            })
        })
        .collect()
}

/// Whether every point of `a` lies within `d` of some point of `b` moved by
/// `shift`, and the other way round.
fn within(a: &[Pt], b: &[Pt], shift: Pt, d: f32) -> bool {
    let d2 = d * d;
    let one_way = |xs: &[Pt], ys: &[Pt], s: Pt| xs.iter().all(|&x| ys.iter().any(|&y| { let v = x - (y + s); v.dot(v) <= d2 }));
    one_way(a, b, shift) && one_way(b, a, shift * -1.)
}

fn rounded(p: Pt) -> GridPt {
    GridPt { x: p.x.round() as i32, y: p.y.round() as i32 }
}

/// Leader clustering state: each group's leading piece, leaders by size
/// key, and every piece's group with its offset from the leader.
#[derive(Default)]
struct Groups {
    leaders: Vec<usize>,
    by_key: HashMap<(usize, i32, i32), Vec<usize>>,
    members: Vec<(usize, usize, GridPt)>,
}
impl Groups {
    /// Piece `i` joins group `found` at its offset, or leads a new group.
    fn add(mut self, i: usize, key: (usize, i32, i32), found: Option<(usize, GridPt)>) -> Self {
        let (l, shift) = found.unwrap_or_else(|| {
            let l = self.leaders.len();
            self.leaders.push(i);
            self.by_key.entry(key).or_default().push(l);
            (l, GridPt::default())
        });
        self.members.push((i, l, shift));
        self
    }
}

/// Library shapes and, per token, the contours each use replaces.
pub struct Proposal {
    pub library: Vec<Vec<StoredContour>>,
    pub uses: Vec<Vec<(Vec<usize>, Use)>>,
}

/// Groups small original pieces by leader clustering: each piece joins the
/// first earlier leader of the same contour count and size within
/// `near_px`, at the whole-step offset that aligns their centroids, or
/// leads a new group. Groups of one are dropped. `tight(token, contours)`
/// fits a leader's piece, in coarse grid steps from the token's origin.
/// `inputs[i]` is None for tokens not on the coarse grid.
pub fn propose(inputs: &[Option<Input>], s: &Settings, tight: impl Fn(usize, &[usize]) -> Vec<StoredContour> + Sync) -> Proposal {
    let smalls: Vec<Small> = inputs.iter().enumerate().filter_map(|(i, t)| t.as_ref().map(|t| small_pieces(i, t, s))).flatten().collect();
    let near = s.near_px / BASE;
    let groups = smalls.iter().enumerate().fold(Groups::default(), |g, (i, p)| {
        let keys = (-1..=1).flat_map(|dw| (-1..=1).map(move |dh| (p.key.0, p.key.1 + dw, p.key.2 + dh)));
        let found = keys.flat_map(|k| g.by_key.get(&k).into_iter().flatten().copied()).find_map(|l| {
            let lead = &smalls[g.leaders[l]];
            let shift = rounded(p.centroid - lead.centroid);
            let d = shift.font(1.);
            let (lo, hi) = (lead.lo + d - p.lo, lead.hi + d - p.hi);
            let boxed = [lo.x, lo.y, hi.x, hi.y].iter().all(|v| v.abs() <= near);
            (boxed && within(&p.samples, &lead.samples, d, near)).then_some((l, shift))
        });
        g.add(i, p.key, found)
    });
    let Groups { leaders, members, .. } = groups;
    let counts = members.iter().fold(vec![0usize; leaders.len()], |mut c, m| {
        c[m.1] += 1;
        c
    });
    // Most used first, so frequent shapes get the shortest ids.
    let mut kept: Vec<usize> = (0..leaders.len()).filter(|&l| counts[l] >= 2).collect();
    kept.sort_by_key(|&l| (std::cmp::Reverse(counts[l]), l));
    let id: HashMap<usize, u32> = kept.iter().enumerate().map(|(i, &l)| (l, i as u32)).collect();
    // A shape's anchor is its leader's centroid, rounded.
    let anchor = |l: usize| rounded(smalls[leaders[l]].centroid);
    let library = {
        use rayon::prelude::*;
        kept.par_iter()
            .map(|&l| {
                let lead = &smalls[leaders[l]];
                tight(lead.token, &lead.contours)
                    .into_iter()
                    .map(|c| c.into_iter().map(|st| Stored { at: st.at - anchor(l), kind: st.kind }).collect())
                    .collect()
            })
            .collect()
    };
    let uses = members
        .into_iter()
        .filter_map(|(i, l, shift)| id.get(&l).map(|&id| (i, Use { id, at: anchor(l) + shift })))
        .fold(vec![Vec::new(); inputs.len()], |mut out, (i, u)| {
            out[smalls[i].token].push((smalls[i].contours.clone(), u));
            out
        });
    Proposal { library, uses }
}
