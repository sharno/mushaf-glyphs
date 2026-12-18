//! A word split into pieces: each outer contour with the openings inside it.
//! A piece is the unit that may be shared or moved, so an opening can never
//! be left behind by its letter.

use crate::outline::{Contour, Outline, Pt};

#[derive(Clone, Debug)]
pub struct Piece {
    /// Indices into the word's contours: the outer contour first, then holes.
    pub contours: Vec<usize>,
}

/// Polygon through every stored point; close enough for area signs and
/// containment of whole contours.
fn polygon(c: &Contour) -> Vec<Pt> {
    std::iter::once(c.start)
        .chain(c.segs.iter().flat_map(|s| s.points()))
        .collect()
}
pub fn signed_area(c: &Contour) -> f32 {
    let p = polygon(c);
    p.iter().zip(p.iter().cycle().skip(1)).map(|(a, b)| a.cross(*b)).sum::<f32>() / 2.
}
fn contains(poly: &[Pt], q: Pt) -> bool {
    poly.iter()
        .zip(poly.iter().cycle().skip(1))
        .filter(|(a, b)| (a.y > q.y) != (b.y > q.y) && q.x < a.x + (q.y - a.y) / (b.y - a.y) * (b.x - a.x))
        .count()
        % 2
        == 1
}

pub fn pieces(word: &Outline) -> Vec<Piece> {
    let areas: Vec<f32> = word.0.iter().map(signed_area).collect();
    // Outer contours wind like the largest one; holes wind the other way.
    let Some(sign) = areas.iter().copied().max_by(|a, b| a.abs().total_cmp(&b.abs())).map(f32::signum) else {
        return Vec::new();
    };
    let polys: Vec<Vec<Pt>> = word.0.iter().map(polygon).collect();
    let outers: Vec<usize> = (0..word.0.len()).filter(|&i| areas[i].signum() == sign).collect();
    // The smallest outer contour holding a hole's first point owns it.
    let owner = |h: usize| {
        outers
            .iter()
            .copied()
            .filter(|&o| contains(&polys[o], word.0[h].start))
            .min_by(|&a, &b| areas[a].abs().total_cmp(&areas[b].abs()))
    };
    let holes: Vec<(usize, Option<usize>)> =
        (0..word.0.len()).filter(|&i| areas[i].signum() != sign).map(|h| (h, owner(h))).collect();
    let owned = outers.iter().map(|&o| Piece {
        contours: std::iter::once(o)
            .chain(holes.iter().filter(|&&(_, w)| w == Some(o)).map(|&(h, _)| h))
            .collect(),
    });
    // A hole inside no outer contour still has to be drawn: keep it alone.
    let orphans = holes.iter().filter(|(_, w)| w.is_none()).map(|&(h, _)| Piece { contours: vec![h] });
    owned.chain(orphans).collect()
}

impl Piece {
    pub fn outline(&self, word: &Outline) -> Outline {
        Outline(self.contours.iter().map(|&i| word.0[i].clone()).collect())
    }
}
