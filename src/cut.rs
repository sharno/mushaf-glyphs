//! Letters: each joined letter group cut at its connections, so letters can
//! be shared across different words. A connection is where a vertical line
//! crosses the group's ink exactly once, as a thin stroke, with ink on both
//! sides. A short connection is cut in its middle; a long one (kashida) is
//! cut at both ends, so the bar between becomes its own piece and a letter's
//! shape does not depend on how far its word is stretched.
//!
//! Cut pieces overlap a little at each cut, so fits made from different
//! words still join without a crack. Together they cover exactly the ink of
//! the group. Dots and marks are left as they are.

use crate::outline::{Contour, Outline, Pt, Seg};
use crate::piece;
use i_overlay::core::fill_rule::FillRule;
use i_overlay::core::overlay_rule::OverlayRule;
use i_overlay::float::single::SingleFloatOverlay;

#[derive(Clone, Copy, Debug)]
pub struct Settings {
    /// Pieces under this size (longer side, px) are dots and marks.
    pub min_body_px: f32,
    /// A connection's ink is at most this many times the group's mean
    /// stroke width tall.
    pub thin: f32,
    /// Shortest connection that is cut, px.
    pub min_run_px: f32,
    /// Connections at least this long are cut at both ends.
    pub bar_px: f32,
    /// How far a cut piece reaches past its cut, px.
    pub overlap_px: f32,
    /// Narrowest cut piece, px: closer cuts are dropped.
    pub min_piece_px: f32,
    /// Letters join on the baseline: a connection's ink lies within this
    /// many px of it.
    pub baseline_px: f32,
    /// Least ink beyond the first and last cut, px²: less is the tip of a
    /// tail, not a letter.
    pub end_area_px2: f32,
}
pub const SETTINGS: Settings =
    Settings { min_body_px: 12., thin: 1.4, min_run_px: 1., bar_px: 4., overlap_px: 0.25, min_piece_px: 3., baseline_px: 4., end_area_px2: 40. };

/// Column step of the scan, px.
const STEP: f32 = 0.25;

/// Ink intervals along the vertical line at `x` under the nonzero rule.
fn column(rings: &[Vec<Pt>], x: f32) -> Vec<(f32, f32)> {
    let mut hits: Vec<(f32, i32)> = rings
        .iter()
        .flat_map(|r| r.windows(2))
        .filter_map(|ab| {
            let (a, b) = (ab[0], ab[1]);
            let crosses = (a.x <= x && x < b.x) || (b.x <= x && x < a.x);
            crosses.then(|| (a.y + (x - a.x) / (b.x - a.x) * (b.y - a.y), if b.x > a.x { 1 } else { -1 }))
        })
        .collect();
    hits.sort_by(|a, b| a.0.total_cmp(&b.0));
    hits.iter()
        .scan((0, 0f32), |(w, from), &(y, d)| {
            let before = *w;
            *w += d;
            let out = match (before == 0, *w == 0) {
                (true, false) => {
                    *from = y;
                    None
                }
                (false, true) => Some((*from, y)),
                _ => None,
            };
            Some(out)
        })
        .flatten()
        .collect()
}

/// Cut positions, px, for one piece's rings.
fn cuts(rings: &[Vec<Pt>], s: &Settings) -> Vec<f32> {
    let (lo, hi) = rings.iter().flatten().fold((f32::MAX, f32::MIN), |(l, h), p| (l.min(p.x), h.max(p.x)));
    let area: f32 = rings.iter().map(|r| r.windows(2).map(|ab| ab[0].cross(ab[1])).sum::<f32>() / 2.).sum::<f32>().abs();
    let perimeter: f32 = rings.iter().map(|r| r.windows(2).map(|ab| (ab[1] - ab[0]).len()).sum::<f32>()).sum();
    let thin = s.thin * 2. * area / perimeter.max(1e-6);
    let xs: Vec<f32> = (1..).map(|i| lo + i as f32 * STEP).take_while(|&x| x < hi).collect();
    let columns: Vec<Vec<(f32, f32)>> = xs.iter().map(|&x| column(rings, x)).collect();
    // Ink area left of each column.
    let left: Vec<f32> = columns.iter().scan(0., |a, c| {
        *a += c.iter().map(|(y0, y1)| y1 - y0).sum::<f32>() * STEP;
        Some(*a)
    }).collect();
    let total = left.last().copied().unwrap_or(0.);
    let area_left = |x: f32| left[(((x - lo) / STEP) as usize).min(left.len() - 1)];
    let is_thin: Vec<bool> = columns
        .iter()
        .map(|c| match c.as_slice() {
            [(a, b)] => b - a <= thin && a.abs().min(b.abs()).min(if a * b < 0. { 0. } else { f32::MAX }) <= s.baseline_px,
            _ => false,
        })
        .collect();
    // Runs of thin columns with ink beyond both ends.
    let runs: Vec<(f32, f32)> = is_thin
        .iter()
        .enumerate()
        .fold(Vec::<(usize, usize)>::new(), |mut runs, (i, &t)| {
            match (t, runs.last_mut()) {
                (true, Some(r)) if r.1 + 1 == i => r.1 = i,
                (true, _) => runs.push((i, i)),
                (false, _) => {}
            }
            runs
        })
        .into_iter()
        .filter(|&(a, b)| a > 0 && b + 1 < xs.len())
        .map(|(a, b)| (xs[a], xs[b]))
        .filter(|(a, b)| b - a >= s.min_run_px)
        .collect();
    let wanted = runs.into_iter().flat_map(|(a, b)| {
        if b - a >= s.bar_px { vec![a + STEP, b - STEP] } else { vec![(a + b) / 2.] }
    });
    // Keep cuts at least `min_piece_px` from each other and from the ends,
    // with a letter's worth of ink beyond the outermost ones.
    let spaced = wanted.fold(Vec::<f32>::new(), |mut kept, c| {
        let last = kept.last().copied().unwrap_or(lo);
        if c - last >= s.min_piece_px && hi - c >= s.min_piece_px {
            kept.push(c);
        }
        kept
    });
    spaced.into_iter().filter(|&c| area_left(c) >= s.end_area_px2 && total - area_left(c) >= s.end_area_px2).collect()
}

fn signed(r: &[Pt]) -> f32 {
    r.iter().zip(r.iter().cycle().skip(1)).map(|(a, b)| a.cross(*b)).sum::<f32>() / 2.
}

/// The word with every body cut at its connections, in font units. Pieces
/// that are not cut keep their original contours.
pub fn letters(word: &Outline, scale: f32, s: &Settings) -> Outline {
    // Outer contours wind like the word's largest contour.
    let sign = word.0.iter().map(piece::signed_area).max_by(|a, b| a.abs().total_cmp(&b.abs())).map_or(1., f32::signum);
    Outline(piece::pieces(word).iter().flat_map(|p| cut_piece(&p.outline(word), scale, sign, s)).collect())
}

/// Where `letters` cuts a word: the vertical cut line and the connection's
/// ink across it, in font units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Seam {
    pub x: f32,
    pub y0: f32,
    pub y1: f32,
}

pub fn seams(word: &Outline, scale: f32, s: &Settings) -> Vec<Seam> {
    piece::pieces(word)
        .iter()
        .flat_map(|p| {
            let (rings, at) = plan(&p.outline(word), scale, s);
            at.into_iter()
                .filter_map(|x| match column(&rings, x).as_slice() {
                    [(y0, y1)] => Some(Seam { x: x / scale, y0: y0 / scale, y1: y1 / scale }),
                    _ => None,
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

/// A piece's rings in px and where to cut them.
fn plan(o: &Outline, scale: f32, s: &Settings) -> (Vec<Vec<Pt>>, Vec<f32>) {
    let big = o.bounds().is_some_and(|b| b.width().max(b.height()) * scale >= s.min_body_px);
    let rings = o.flatten(scale, 0.02);
    let at = if big { cuts(&rings, s) } else { Vec::new() };
    (rings, at)
}

fn cut_piece(o: &Outline, scale: f32, sign: f32, s: &Settings) -> Vec<Contour> {
    let (rings, at) = plan(o, scale, s);
    if at.is_empty() {
        return o.0.clone();
    }
    // Rings without the repeated start, in px.
    let subject: Vec<Vec<[f64; 2]>> = rings
        .iter()
        .map(|r| r.split_last().map_or(&[][..], |(_, ring)| ring).iter().map(|q| [f64::from(q.x), f64::from(q.y)]).collect())
        .collect();
    let (lo, hi) = rings.iter().flatten().fold((Pt::new(f32::MAX, f32::MAX), Pt::new(f32::MIN, f32::MIN)), |(l, h), q| {
        (Pt::new(l.x.min(q.x), l.y.min(q.y)), Pt::new(h.x.max(q.x), h.y.max(q.y)))
    });
    let edges: Vec<f32> = std::iter::once(lo.x - 1.).chain(at.iter().copied()).chain(std::iter::once(hi.x + 1.)).collect();
    let (ylo, yhi) = (f64::from(lo.y) - 1., f64::from(hi.y) + 1.);
    edges
        .windows(2)
        .flat_map(|w| {
            let (a, b) = (f64::from(w[0] - s.overlap_px), f64::from(w[1] + s.overlap_px));
            let slab = vec![[a, ylo], [b, ylo], [b, yhi], [a, yhi]];
            subject.overlay(&slab, OverlayRule::Intersect, FillRule::NonZero)
        })
        .flat_map(|shape| {
            // A shape's largest ring is its outside, the rest openings.
            let rings: Vec<Vec<Pt>> = shape.into_iter().map(|r| r.into_iter().map(|[x, y]| Pt::new(x as f32 / scale, y as f32 / scale)).collect()).collect();
            let outer = (0..rings.len()).max_by(|&a, &b| signed(&rings[a]).abs().total_cmp(&signed(&rings[b]).abs()));
            rings.into_iter().enumerate().filter_map(move |(k, pts)| {
                let want = if Some(k) == outer { sign } else { -sign };
                let pts = if signed(&pts).signum() == want { pts } else { pts.into_iter().rev().collect() };
                ring_contour(&pts)
            })
        })
        .collect()
}

fn ring_contour(pts: &[Pt]) -> Option<Contour> {
    let (first, rest) = pts.split_first()?;
    (rest.len() >= 2).then(|| Contour { start: *first, segs: rest.iter().chain(std::iter::once(first)).map(|&p| Seg::Line(p)).collect() })
}
