//! The archive that replaces the 604 page fonts: per page the row token
//! counts, then each token's advance and outline, plus a library of small
//! shapes (dots and marks) that tokens place by id and position.
//!
//! The page JSON keeps text, locations and row kinds; tokens are matched to
//! it by order. One range-coded stream; `code` serves both directions.

use crate::fit::Fit;
use crate::grid::{self, Grid, GridPt, Stored, StoredContour};
use crate::outline::{Kind, Outline};
use crate::source::{Scale, page_scale};
use crate::rc::{Coder, Decoder, Encoder, Flag, Int, Uint};
use anyhow::{Result, ensure};

const MAGIC: &[u8; 4] = b"MPA1";
/// Coarse grid step in display pixels; finer levels divide it.
pub const BASE: f32 = 0.25;

/// A library shape placed in a coarse token, `at` in coarse grid steps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Use {
    pub id: u32,
    pub at: GridPt,
}

/// A token's outline by grid level. Library shapes are on the coarse grid,
/// so only coarse tokens place them.
#[derive(Clone, Debug, PartialEq)]
pub enum Shape {
    Coarse { own: Vec<StoredContour>, uses: Vec<Use> },
    Fine(Vec<StoredContour>),
    /// The original points in font units.
    Units(Vec<StoredContour>),
}
impl Shape {
    pub fn of(fit: Fit) -> Self {
        match fit.grid {
            Grid::Coarse => Shape::Coarse { own: fit.contours, uses: Vec::new() },
            Grid::Fine => Shape::Fine(fit.contours),
            Grid::Units => Shape::Units(fit.contours),
        }
    }
    pub fn grid(&self) -> Grid {
        match self {
            Shape::Coarse { .. } => Grid::Coarse,
            Shape::Fine(_) => Grid::Fine,
            Shape::Units(_) => Grid::Units,
        }
    }
    /// Contours stored for this token itself.
    pub fn own(&self) -> &[StoredContour] {
        match self {
            Shape::Coarse { own, .. } | Shape::Fine(own) | Shape::Units(own) => own,
        }
    }
    pub fn uses(&self) -> &[Use] {
        match self {
            Shape::Coarse { uses, .. } => uses,
            Shape::Fine(_) | Shape::Units(_) => &[],
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Token {
    /// Advance in font units.
    pub advance: u32,
    pub shape: Shape,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Page {
    pub em: u16,
    pub rows: Vec<u8>,
    pub tokens: Vec<Token>,
}

/// Library shapes: contours in coarse grid steps from the shape's anchor.
#[derive(Clone, Debug, Default)]
pub struct Archive {
    pub library: Vec<Vec<StoredContour>>,
    pub pages: Vec<Page>,
}

impl Archive {
    /// Hifz's scale for page `number` (1-based), from the stored advances.
    pub fn scale(&self, number: u16, p: &Page) -> Scale {
        let widest = p
            .rows
            .iter()
            .scan(0usize, |at, &n| {
                let row = &p.tokens[*at..*at + n as usize];
                *at += n as usize;
                Some(row.iter().fold(0f32, |w, t| w + t.advance as f32))
            })
            .fold(0f32, f32::max);
        page_scale(number, widest, p.em)
    }
    /// A token's outline in font units as a reader draws it.
    pub fn outline(&self, t: &Token, scale: Scale) -> Outline {
        grid::decode(&self.contours(t), t.shape.grid().units(BASE, scale.0))
    }
    /// A token's full contour set on its own grid: own contours, then each
    /// used library shape moved to its place.
    pub fn contours(&self, t: &Token) -> Vec<StoredContour> {
        let placed = t.shape.uses().iter().flat_map(|u| {
            self.library[u.id as usize].iter().map(move |c| c.iter().map(|s| Stored { at: s.at + u.at, kind: s.kind }).collect())
        });
        t.shape.own().iter().cloned().chain(placed).collect()
    }
}

/// Adaptive models for every field, each with its own contexts.
#[derive(Default)]
struct Models {
    count: Uint,
    em: Int,
    rows: Uint,
    tokens: Uint,
    advance: Uint,
    coarse: Flag,
    fine: Flag,
    contours: Uint,
    points: [Uint; 3],
    start: [Int; 2],
    /// On-curve flag by the previous two points' kinds, and for a
    /// contour's first point.
    on: [Flag; 5],
    coord: Vec<Int>,
    uses: Uint,
    id: Uint,
    place: [Int; 2],
}

/// Magnitude buckets of the previous step, which sets the scale of the next.
const BUCKETS: usize = 6;
fn bucket(d: i32) -> usize {
    match d.unsigned_abs() {
        0..=1 => 0,
        2..=3 => 1,
        4..=7 => 2,
        8..=15 => 3,
        16..=31 => 4,
        _ => 5,
    }
}

impl Models {
    fn new() -> Self {
        Self { coord: vec![Int::default(); 2 * 4 * BUCKETS * BUCKETS], ..Default::default() }
    }
}

fn ix(k: Kind) -> usize {
    match k {
        Kind::On => 0,
        Kind::Quad => 1,
    }
}

/// A point's kind, by the previous two kinds; `ctx` 4 is a contour's first
/// point.
fn kind(c: &mut impl Coder, m: &mut Models, ctx: usize, want: Option<Kind>) -> Kind {
    if m.on[ctx].code(c, want == Some(Kind::On)) { Kind::On } else { Kind::Quad }
}

/// Codes one contour's points after its start. Each point is predicted by
/// continuing half the previous step; the residual's contexts are the axis,
/// the kinds of this and the previous point, and the size of the previous
/// step.
fn points(c: &mut impl Coder, m: &mut Models, n: usize, start: Stored, src: Option<&[Stored]>) -> StoredContour {
    (1..n).fold(vec![start], |mut out, i| {
        let s = src.map(|s| s[i]);
        let prev = out[i - 1];
        let before = if i >= 2 { out[i - 2].kind } else { Kind::On };
        let step = if i >= 2 { prev.at - out[i - 2].at } else { GridPt::default() };
        let k = kind(c, m, ix(prev.kind) * 2 + ix(before), s.map(|s| s.kind));
        // Half the previous step, rounded symmetrically: measured best among
        // 0, 1/2, 3/4 and full steps and a constant-turn extrapolation.
        let half = |v: i32| (v + v.signum()) / 2;
        let pred = prev.at + GridPt { x: half(step.x), y: half(step.y) };
        let ctx = |axis: usize| (((axis * 4 + ix(prev.kind) * 2 + ix(k)) * BUCKETS + bucket(step.x)) * BUCKETS) + bucket(step.y);
        let want = s.map_or(GridPt::default(), |s| s.at - pred);
        let dx = m.coord[ctx(0)].code(c, want.x);
        let dy = m.coord[ctx(1)].code(c, want.y);
        out.push(Stored { at: pred + GridPt { x: dx, y: dy }, kind: k });
        out
    })
}

fn contours(c: &mut impl Coder, m: &mut Models, level: usize, src: Option<&[StoredContour]>) -> Vec<StoredContour> {
    let n = m.contours.code(c, src.map_or(0, |s| s.len() as u32)) as usize;
    (0..n).fold((Vec::new(), GridPt::default()), |(mut out, origin), i| {
        let s = src.map(|s| s[i].as_slice());
        let len = m.points[level].code(c, s.map_or(0, |s| s.len() as u32 - 1)) as usize + 1;
        let first = s.map(|s| s[0]);
        let want = first.map_or(GridPt::default(), |f| f.at - origin);
        let at = origin + GridPt { x: m.start[0].code(c, want.x), y: m.start[1].code(c, want.y) };
        let k = kind(c, m, 4, first.map(|f| f.kind));
        let contour = points(c, m, len, Stored { at, kind: k }, s);
        out.push(contour);
        (out, at)
    })
    .0
}

fn token(c: &mut impl Coder, m: &mut Models, src: Option<&Token>) -> Token {
    let advance = m.advance.code(c, src.map_or(0, |t| t.advance));
    let grid = src.map(|t| t.shape.grid());
    let level = if m.coarse.code(c, grid == Some(Grid::Coarse)) {
        Grid::Coarse
    } else if m.fine.code(c, grid == Some(Grid::Fine)) {
        Grid::Fine
    } else {
        Grid::Units
    };
    let own = contours(c, m, level.code() as usize, src.map(|t| t.shape.own()));
    let shape = match level {
        Grid::Coarse => Shape::Coarse { uses: uses(c, m, &own, src.map(|t| t.shape.uses())), own },
        Grid::Fine => Shape::Fine(own),
        Grid::Units => Shape::Units(own),
    };
    Token { advance, shape }
}

/// Library uses, each placed from the previous one (the first from the
/// token's first own point).
fn uses(c: &mut impl Coder, m: &mut Models, own: &[StoredContour], src: Option<&[Use]>) -> Vec<Use> {
    let origin = own.first().map_or(GridPt::default(), |c| c[0].at);
    let n = m.uses.code(c, src.map_or(0, |u| u.len() as u32)) as usize;
    (0..n)
        .fold((Vec::new(), origin), |(mut out, last), i| {
            let u = src.map(|u| u[i]);
            let id = m.id.code(c, u.map_or(0, |u| u.id));
            let want = u.map_or(GridPt::default(), |u| u.at - last);
            let at = last + GridPt { x: m.place[0].code(c, want.x), y: m.place[1].code(c, want.y) };
            out.push(Use { id, at });
            (out, at)
        })
        .0
}

fn page(c: &mut impl Coder, m: &mut Models, prev_em: u16, src: Option<&Page>) -> Page {
    let em = (prev_em as i32 + m.em.code(c, src.map_or(0, |p| p.em as i32 - prev_em as i32))) as u16;
    let rows: Vec<u8> = (0..m.rows.code(c, src.map_or(0, |p| p.rows.len() as u32)))
        .map(|i| m.tokens.code(c, src.map_or(0, |p| p.rows[i as usize] as u32)) as u8)
        .collect();
    let n: usize = rows.iter().map(|&r| r as usize).sum();
    let tokens = (0..n).map(|i| token(c, m, src.map(|p| &p.tokens[i]))).collect();
    Page { em, rows, tokens }
}

fn archive(c: &mut impl Coder, src: Option<&Archive>) -> Archive {
    let mut m = Models::new();
    let shapes = m.count.code(c, src.map_or(0, |a| a.library.len() as u32)) as usize;
    let library = (0..shapes).map(|i| contours(c, &mut m, 0, src.map(|a| a.library[i].as_slice()))).collect();
    let pages = m.count.code(c, src.map_or(0, |a| a.pages.len() as u32)) as usize;
    let pages = (0..pages)
        .fold(Vec::<Page>::new(), |mut out, i| {
            let prev = out.last().map_or(0, |p| p.em);
            out.push(page(c, &mut m, prev, src.map(|a| &a.pages[i])));
            out
        });
    Archive { library, pages }
}

pub fn pack(a: &Archive) -> Vec<u8> {
    let mut e = Encoder::default();
    archive(&mut e, Some(a));
    [MAGIC.as_slice(), &e.finish()].concat()
}

pub fn unpack(bytes: &[u8]) -> Result<Archive> {
    ensure!(bytes.starts_with(MAGIC), "not a {} archive", String::from_utf8_lossy(MAGIC));
    let a = archive(&mut Decoder::new(&bytes[MAGIC.len()..]), None);
    let bad = a.pages.iter().flat_map(|p| &p.tokens).flat_map(|t| t.shape.uses()).any(|u| u.id as usize >= a.library.len());
    ensure!(!bad, "token uses a library shape that does not exist");
    ensure!(a.pages.len() == crate::source::PAGES as usize, "archive has {} pages", a.pages.len());
    Ok(a)
}
