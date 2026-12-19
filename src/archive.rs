//! The archive that replaces the 604 page fonts: per page the row token
//! counts, then each token's advance and outline, plus a library of small
//! shapes (dots and marks) that tokens place by id and position.
//!
//! The page JSON keeps text, locations and row kinds; tokens are matched to
//! it by order. Every page is its own range-coded stream, so a reader
//! decodes any page without the others. What pages share (the library and
//! each model's starting probabilities, trained over the whole book) is
//! decoded once up front. One generic code path serves both directions.

use crate::fit::Fit;
use crate::grid::{self, Grid, GridPt, Stored, StoredContour};
use crate::outline::{Kind, Outline};
use crate::source::{Scale, page_scale};
use crate::rc::{Coder, Cost, Decoder, Encoder, Flag, Int, Prior, Prob, Tally, Uint, Visit};
use anyhow::{Context, Result, ensure};
use rayon::prelude::*;
use std::num::NonZeroU32;

const MAGIC: &[u8; 4] = b"MPA3";
/// MPA2 had no placement step: every use is on the coarse grid.
const MAGIC_V2: &[u8; 4] = b"MPA2";

/// Which layout an archive was written in; only the shared stream differs.
#[derive(Clone, Copy)]
enum Format {
    V2,
    V3,
}
/// A probability seen fewer times than this keeps the default start: a
/// stored prior costs about a byte, more than a rarely used one saves.
const PRIOR_MIN: u32 = 32;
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

/// A library shape: contours in coarse grid steps from its anchor, and the
/// anchor itself, where the shape sat in the token it was made from. The
/// anchor's height predicts where uses place the shape: marks above, bodies
/// on the baseline.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Entry {
    pub anchor: GridPt,
    pub contours: Vec<StoredContour>,
}

/// The grid library shapes are placed on, in coarse steps: anchors and
/// use places are multiples of it. Coarser costs fewer bits per use and
/// moves each use up to half a step more.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Step(NonZeroU32);
impl Step {
    pub const FINEST: Step = Step(NonZeroU32::MIN);
    pub fn new(steps: u32) -> Option<Step> {
        NonZeroU32::new(steps).map(Step)
    }
    pub fn get(self) -> i32 {
        self.0.get() as i32
    }
}

#[derive(Clone, Debug)]
pub struct Archive {
    pub library: Vec<Entry>,
    pub step: Step,
    pub pages: Vec<Page>,
}

/// The library as page coding sees it.
#[derive(Clone, Copy)]
struct Lib<'a> {
    entries: &'a [Entry],
    step: i32,
}

impl Archive {
    fn lib(&self) -> Lib<'_> {
        Lib { entries: &self.library, step: self.step.get() }
    }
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
            self.library[u.id as usize].contours.iter().map(move |c| c.iter().map(|s| Stored { at: s.at + u.at, kind: s.kind }).collect())
        });
        t.shape.own().iter().cloned().chain(placed).collect()
    }
}

/// Adaptive models for every field, each with its own contexts.
#[derive(Clone, Default)]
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
    /// A token's first use's x, then each next use's step left.
    first: Int,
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
    /// Models starting from stored priors, in `visit` order.
    fn with(priors: &[Option<Prior>]) -> Self {
        let mut m = Self::new();
        let mut it = priors.iter();
        m.visit(&mut |p| {
            if let Some(Some(q)) = it.next() {
                *p = Prob::from_prior(*q)
            }
        });
        m
    }
    fn size() -> usize {
        let mut n = 0;
        Self::new().visit(&mut |_| n += 1);
        n
    }
}
impl Visit for Models {
    fn visit(&mut self, f: &mut dyn FnMut(&mut Prob)) {
        let Models { count, em, rows, tokens, advance, coarse, fine, contours, points, start, on, coord, uses, id, first, place } = self;
        count.visit(f);
        em.visit(f);
        rows.visit(f);
        tokens.visit(f);
        advance.visit(f);
        coarse.visit(f);
        fine.visit(f);
        contours.visit(f);
        points.visit(f);
        start.visit(f);
        on.visit(f);
        coord.visit(f);
        uses.visit(f);
        id.visit(f);
        first.visit(f);
        place.visit(f);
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

fn token(c: &mut impl Coder, m: &mut Models, lib: Lib, src: Option<&Token>) -> Token {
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
        Grid::Coarse => Shape::Coarse { uses: uses(c, m, lib, src.map(|t| t.shape.uses())), own },
        Grid::Fine => Shape::Fine(own),
        Grid::Units => Shape::Units(own),
    };
    Token { advance, shape }
}

/// Library uses, right to left as `pack` orders them: the first one's x,
/// then each step left; each height from its shape's anchor. All in
/// placement steps.
fn uses(c: &mut impl Coder, m: &mut Models, lib: Lib, src: Option<&[Use]>) -> Vec<Use> {
    let n = m.uses.code(c, src.map_or(0, |u| u.len() as u32)) as usize;
    let s = lib.step;
    (0..n)
        .fold((Vec::new(), None::<i32>), |(mut out, last), i| {
            let u = src.map(|u| u[i]);
            let id = m.id.code(c, u.map_or(0, |u| u.id));
            let x = match last {
                None => s * m.first.code(c, u.map_or(0, |u| u.at.x.div_euclid(s))),
                Some(x0) => x0 - s * m.place[0].code(c, u.map_or(0, |u| (x0 - u.at.x).div_euclid(s))),
            };
            let y0 = lib.entries.get(id as usize).map_or(0, |e| e.anchor.y);
            let y = y0 + s * m.place[1].code(c, u.map_or(0, |u| (u.at.y - y0).div_euclid(s)));
            out.push(Use { id, at: GridPt { x, y } });
            (out, Some(x))
        })
        .0
}

fn page(c: &mut impl Coder, m: &mut Models, lib: Lib, src: Option<&Page>) -> Page {
    let em = m.count.code(c, src.map_or(0, |p| p.em as u32)) as u16;
    let rows: Vec<u8> = (0..m.rows.code(c, src.map_or(0, |p| p.rows.len() as u32)))
        .map(|i| m.tokens.code(c, src.map_or(0, |p| p.rows[i as usize] as u32)) as u8)
        .collect();
    let n: usize = rows.iter().map(|&r| r as usize).sum();
    let tokens = (0..n).map(|i| token(c, m, lib, src.map(|p| &p.tokens[i]))).collect();
    Page { em, rows, tokens }
}

/// The placement step, then each shape: its anchor in placement steps and
/// its contours.
fn library(c: &mut impl Coder, format: Format, src: Option<(Step, &[Entry])>) -> (Step, Vec<Entry>) {
    let mut m = Models::new();
    let step = match format {
        Format::V2 => NonZeroU32::MIN,
        Format::V3 => NonZeroU32::MIN.saturating_add(m.count.code(c, src.map_or(0, |(s, _)| s.0.get() - 1))),
    };
    let s = step.get() as i32;
    let n = m.count.code(c, src.map_or(0, |(_, l)| l.len() as u32)) as usize;
    let entries = (0..n)
        .map(|i| {
            let e = src.map(|(_, l)| &l[i]);
            let mut at = |k: usize, v: fn(&Entry) -> i32| s * m.start[k].code(c, e.map_or(0, |e| v(e).div_euclid(s)));
            let anchor = GridPt { x: at(0, |e| e.anchor.x), y: at(1, |e| e.anchor.y) };
            Entry { anchor, contours: contours(c, &mut m, 0, e.map(|e| e.contours.as_slice())) }
        })
        .collect();
    (Step(step), entries)
}

/// Each probability's start, or None for the default.
fn priors(c: &mut impl Coder, src: Option<&[Option<Prior>]>) -> Vec<Option<Prior>> {
    let (mut set, mut value) = (Flag::default(), vec![Prob::default(); 256]);
    (0..Models::size())
        .map(|i| {
            let want = src.and_then(|s| s[i]);
            set.code(c, want.is_some()).then(|| {
                let v = (0..8).fold(1usize, |node, j| {
                    let b = want.is_some_and(|q| (q.0 >> (7 - j)) & 1 == 1);
                    (node << 1) | c.bit(&mut value[node], b) as usize
                });
                Prior((v - 256) as u8)
            })
        })
        .collect()
}

/// Starting probabilities: each one's share over the whole book.
fn train(lib: Lib, pages: &[Page]) -> Vec<Option<Prior>> {
    let mut m = Models::new();
    pages.iter().for_each(|p| {
        page(&mut Tally, &mut m, lib, Some(p));
    });
    let mut out = Vec::new();
    m.visit(&mut |p| out.push(p.prior(PRIOR_MIN)));
    out
}

/// Bytes each field of the pages costs, starting from the trained priors
/// as a reader does.
pub fn costs(a: &Archive) -> Vec<(&'static str, f64)> {
    let start = Models::with(&train(a.lib(), &a.pages));
    let spent = a.pages.par_iter().map(|p| {
        let mut m = start.clone();
        page(&mut Cost, &mut m, a.lib(), Some(p));
        m
    });
    let field = |m: &mut Models| -> Vec<f64> {
        let total = |v: &mut dyn Visit| {
            let mut t = 0.;
            v.visit(&mut |p| t += p.spent());
            t
        };
        let Models { count, em, rows, tokens, advance, coarse, fine, contours, points, start, on, coord, uses, id, first, place } = m;
        vec![
            total(count) + total(em) + total(rows) + total(tokens),
            total(advance),
            total(coarse) + total(fine),
            total(contours) + total(points),
            total(start),
            total(on),
            total(coord),
            total(uses),
            total(id),
            total(first) + total(place),
        ]
    };
    let sums = spent.map(|mut m| field(&mut m)).reduce(|| vec![0.; 10], |a, b| a.iter().zip(&b).map(|(x, y)| x + y).collect());
    ["layout", "advances", "grid", "contour and point counts", "contour starts", "point kinds", "point positions", "use counts", "use ids", "use places"]
        .into_iter()
        .zip(sums.into_iter().map(|b| b / 8.))
        .collect()
}

fn varint(v: usize) -> Vec<u8> {
    let bytes = std::iter::successors(Some(v), |&r| (r >= 0x80).then_some(r >> 7));
    bytes.map(|r| (r & 0x7F) as u8 | if r >= 0x80 { 0x80 } else { 0 }).collect()
}
/// Reads a varint, returning it and the rest.
fn read_varint(b: &[u8]) -> Option<(usize, &[u8])> {
    let n = b.iter().position(|&x| x & 0x80 == 0)? + 1;
    let v = b[..n].iter().rev().fold(0usize, |v, &x| (v << 7) | (x & 0x7F) as usize);
    Some((v, &b[n..]))
}

/// Layout: magic, page count, byte lengths of the shared stream and of each
/// page, then the streams.
pub fn pack(a: &Archive) -> Vec<u8> {
    let trained = train(a.lib(), &a.pages);
    let shared = {
        let mut e = Encoder::default();
        priors(&mut e, Some(&trained));
        library(&mut e, Format::V3, Some((a.step, &a.library)));
        e.finish()
    };
    let start = Models::with(&trained);
    let pages: Vec<Vec<u8>> = a
        .pages
        .par_iter()
        .map(|p| {
            let mut e = Encoder::default();
            page(&mut e, &mut start.clone(), a.lib(), Some(p));
            e.finish()
        })
        .collect();
    let index: Vec<u8> = [pages.len(), shared.len()].into_iter().chain(pages.iter().map(Vec::len)).flat_map(varint).collect();
    [MAGIC.as_slice(), &index, &shared, &pages.concat()].concat()
}

/// An archive opened for random access: the shared part decoded, pages
/// still coded.
pub struct Packed<'a> {
    pub library: Vec<Entry>,
    pub step: Step,
    start: Models,
    pages: Vec<&'a [u8]>,
}

impl<'a> Packed<'a> {
    pub fn open(bytes: &'a [u8]) -> Result<Self> {
        let (format, body) = match bytes.split_at_checked(MAGIC.len()) {
            Some((m, body)) if m == MAGIC => (Format::V3, body),
            Some((m, body)) if m == MAGIC_V2 => (Format::V2, body),
            _ => anyhow::bail!("not a {} archive", String::from_utf8_lossy(MAGIC)),
        };
        let (n, rest) = read_varint(body).context("page count")?;
        let (lens, rest) = (0..=n).try_fold((Vec::new(), rest), |(mut v, r), _| {
            let (len, r) = read_varint(r)?;
            v.push(len);
            Some((v, r))
        }).context("index")?;
        ensure!(lens.iter().sum::<usize>() == rest.len(), "index does not match the data");
        let (streams, _) = lens.iter().fold((Vec::new(), rest), |(mut v, r), &len| {
            let (a, b) = r.split_at(len);
            v.push(a);
            (v, b)
        });
        let (shared, pages) = streams.split_first().context("shared stream")?;
        let mut d = Decoder::new(shared);
        let start = Models::with(&priors(&mut d, None));
        let (step, library) = library(&mut d, format, None);
        Ok(Self { library, step, start, pages: pages.to_vec() })
    }
    pub fn pages(&self) -> usize {
        self.pages.len()
    }
    /// Decodes page `i` (0-based) alone.
    pub fn page(&self, i: usize) -> Result<Page> {
        let bytes = self.pages.get(i).with_context(|| format!("no page {}", i + 1))?;
        let p = page(&mut Decoder::new(bytes), &mut self.start.clone(), Lib { entries: &self.library, step: self.step.get() }, None);
        let bad = p.tokens.iter().flat_map(|t| t.shape.uses()).any(|u| u.id as usize >= self.library.len());
        ensure!(!bad, "page {}: a token uses a library shape that does not exist", i + 1);
        Ok(p)
    }
}

pub fn unpack(bytes: &[u8]) -> Result<Archive> {
    let p = Packed::open(bytes)?;
    ensure!(p.pages() == crate::source::PAGES as usize, "archive has {} pages", p.pages());
    let pages = (0..p.pages()).into_par_iter().map(|i| p.page(i)).collect::<Result<_>>()?;
    Ok(Archive { library: p.library, step: p.step, pages })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square(x: i32, y: i32, n: i32) -> StoredContour {
        [(x, y), (x + n, y), (x + n, y + n), (x, y + n)].iter().map(|&(x, y)| Stored { at: GridPt { x, y }, kind: Kind::On }).collect()
    }
    fn book() -> Archive {
        let token = |k: i32| Token { advance: 100 + k as u32, shape: Shape::Coarse { own: vec![square(k, 2 * k, 10 + k)], uses: vec![Use { id: (k % 2) as u32, at: GridPt { x: k, y: -k } }] } };
        let pages = (0..5).map(|p| Page { em: 2500, rows: vec![2, 1], tokens: (0..3).map(|t| token(p * 3 + t)).collect() }).collect();
        Archive {
            library: vec![
                Entry { anchor: GridPt { x: 3, y: 9 }, contours: vec![square(0, 0, 4)] },
                Entry { anchor: GridPt { x: -2, y: 1 }, contours: vec![square(1, 1, 3), square(5, 5, 2)] },
            ],
            step: Step::FINEST,
            pages,
        }
    }

    #[test]
    fn varints_round_trip() {
        [0usize, 1, 127, 128, 300, 1 << 20, usize::MAX >> 1].into_iter().for_each(|v| {
            let b = varint(v);
            assert_eq!(read_varint(&b), Some((v, &[][..])));
        });
    }

    #[test]
    fn any_page_decodes_alone() {
        let a = book();
        let bytes = pack(&a);
        let p = Packed::open(&bytes).expect("opens");
        assert_eq!(p.library, a.library);
        // Each page alone, in reverse order, without decoding the others.
        (0..a.pages.len()).rev().for_each(|i| assert_eq!(p.page(i).expect("decodes"), a.pages[i]));
        assert!(p.page(a.pages.len()).is_err());
    }

    #[test]
    fn coarser_places_round_trip() {
        let on = |v: i32| 3 * v.div_euclid(3);
        let a = book();
        let snap = |u: &Use| Use { at: GridPt { x: on(u.at.x), y: on(u.at.y) }, ..*u };
        let a = Archive {
            library: a.library.iter().map(|e| Entry { anchor: GridPt { x: on(e.anchor.x), y: on(e.anchor.y) }, ..e.clone() }).collect(),
            step: Step::new(3).expect("non-zero"),
            pages: a
                .pages
                .iter()
                .map(|p| Page {
                    tokens: p
                        .tokens
                        .iter()
                        .map(|t| match &t.shape {
                            Shape::Coarse { own, uses } => Token { shape: Shape::Coarse { own: own.clone(), uses: uses.iter().map(snap).collect() }, ..t.clone() },
                            _ => t.clone(),
                        })
                        .collect(),
                    ..p.clone()
                })
                .collect(),
        };
        let bytes = pack(&a);
        let p = Packed::open(&bytes).expect("opens");
        let pages: Vec<Page> = (0..p.pages()).map(|i| p.page(i).expect("decodes")).collect();
        assert_eq!((p.step, p.library, pages), (a.step, a.library, a.pages));
    }
}
