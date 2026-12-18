//! Stored geometry: integer points on a per-word pixel grid, as the archive
//! keeps them. Shared by the encoder and the reader so both rebuild the same
//! outline.

use crate::outline::{Contour, Kind, Outline, Pt, Seg};

/// Grid resolution for one word. The base step in display pixels is a
/// parameter of the whole archive; a word that cannot pass on the coarse
/// grid uses a finer one, and the last resort is the original font units.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Grid {
    Coarse,
    Fine,
    Units,
}
impl Grid {
    pub const ALL: [Grid; 3] = [Grid::Coarse, Grid::Fine, Grid::Units];
    /// Font units per grid step on a page drawn at `scale` px per unit.
    pub fn units(self, base: f32, scale: f32) -> f32 {
        match self {
            Grid::Coarse => base / scale,
            Grid::Fine => base / 4. / scale,
            Grid::Units => 1.,
        }
    }
    pub fn code(self) -> u8 {
        match self {
            Grid::Coarse => 0,
            Grid::Fine => 1,
            Grid::Units => 2,
        }
    }
    pub fn from_code(c: u8) -> Option<Self> {
        Self::ALL.get(c as usize).copied()
    }
}

/// Grid steps from the word's origin.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default, PartialOrd, Ord)]
pub struct GridPt {
    pub x: i32,
    pub y: i32,
}
impl GridPt {
    /// Nearest grid point to `p` in font units, `u` units per step.
    pub fn snap(p: Pt, u: f32) -> Self {
        Self {
            x: (p.x / u).round() as i32,
            y: (p.y / u).round() as i32,
        }
    }
    /// Font units; exact for `u` = 1.
    pub fn font(self, u: f32) -> Pt {
        Pt::new(self.x as f32 * u, self.y as f32 * u)
    }
}
impl std::ops::Sub for GridPt {
    type Output = Self;
    fn sub(self, o: Self) -> Self {
        Self { x: self.x - o.x, y: self.y - o.y }
    }
}
impl std::ops::Add for GridPt {
    type Output = Self;
    fn add(self, o: Self) -> Self {
        Self { x: self.x + o.x, y: self.y + o.y }
    }
}

/// One stored point.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Stored {
    pub at: GridPt,
    pub kind: Kind,
}

pub type StoredContour = Vec<Stored>;

/// Rebuilds the outline in font units, `u` units per grid step.
pub fn decode(contours: &[StoredContour], u: f32) -> Outline {
    Outline(
        contours
            .iter()
            .filter_map(|c| {
                let pts: Vec<(Pt, Kind)> = c.iter().map(|s| (s.at.font(u), s.kind)).collect();
                Contour::from_points(&pts)
            })
            .collect(),
    )
}

/// A contour's own points, snapped: start and line ends on-curve, quadratic
/// controls as such. An on-curve point exactly halfway between two controls
/// is implied, as in TrueType, so it is left out: the reader rebuilds it
/// exactly, while storing it could round it.
pub fn stored_original(c: &Contour, u: f32) -> StoredContour {
    // The closing segment ends at the start, which is already stored.
    let n = c.segs.len();
    let pts: Vec<(Pt, Kind)> = std::iter::once((c.start, Kind::On))
        .chain(c.segs.iter().enumerate().flat_map(|(i, s)| {
            let ctrl = match *s {
                Seg::Line(_) => Vec::new(),
                Seg::Quad(k, _) => vec![(k, Kind::Quad)],
            };
            ctrl.into_iter().chain((i + 1 != n).then_some((s.end(), Kind::On)))
        }))
        .collect();
    let m = pts.len();
    let implied = |i: usize| {
        let (prev, (p, kind), next) = (pts[(i + m - 1) % m], pts[i], pts[(i + 1) % m]);
        kind == Kind::On && prev.1 == Kind::Quad && next.1 == Kind::Quad && (prev.0 + next.0) * 0.5 == p
    };
    (0..m).filter(|&i| !implied(i)).map(|i| Stored { at: GridPt::snap(pts[i].0, u), kind: pts[i].1 }).collect()
}
