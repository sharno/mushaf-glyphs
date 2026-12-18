//! Fitted tokens on disk between the slow fit and the archive steps. A plain
//! fixed-width dump: it only has to be exact, not small.

use crate::fit::Fit;
use crate::grid::{Grid, GridPt, Stored};
use crate::outline::Kind;
use anyhow::{Context, Result, bail, ensure};

/// 0 and 1 are the quadratic and on-curve codes of the first cache files.
fn code(k: Kind) -> u8 {
    match k {
        Kind::Quad => 0,
        Kind::On => 1,
    }
}
fn kind(b: u8) -> Result<Kind> {
    Ok(match b {
        0 => Kind::Quad,
        1 => Kind::On,
        _ => bail!("point kind {b}"),
    })
}

/// What a token's fit was made from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Original,
    /// The original with its letter groups cut (`cut::letters`).
    Cut,
}

/// One token's fit, keyed by its place in the book.
#[derive(Clone, Debug)]
pub struct Fitted {
    pub page: u16,
    pub row: u8,
    pub slot: u8,
    pub source: Source,
    pub fit: Fit,
}

/// The grid code's top bit marks a fit of the cut outline; files written
/// before cutting existed never set it.
const CUT: u8 = 0x80;

pub fn write(all: &[Fitted]) -> Vec<u8> {
    let u32le = |v: usize| (v as u32).to_le_bytes();
    std::iter::once(u32le(all.len()).to_vec())
        .chain(all.iter().map(|t| {
            let head = [t.page.to_le_bytes().as_slice(), &[t.row, t.slot, t.fit.grid.code() | if t.source == Source::Cut { CUT } else { 0 }], &u32le(t.fit.contours.len())].concat();
            let body = t.fit.contours.iter().flat_map(|c| {
                std::iter::once(u32le(c.len()).to_vec()).chain(c.iter().map(|s| [s.at.x.to_le_bytes().as_slice(), &s.at.y.to_le_bytes(), &[code(s.kind)]].concat()))
            });
            std::iter::once(head).chain(body).collect::<Vec<_>>().concat()
        }))
        .collect::<Vec<_>>()
        .concat()
}

struct Reader<'a>(&'a [u8]);
impl Reader<'_> {
    fn take<const N: usize>(&mut self) -> Result<[u8; N]> {
        ensure!(self.0.len() >= N, "cache ends early");
        let (a, b) = self.0.split_at(N);
        self.0 = b;
        Ok(a.try_into()?)
    }
    fn u32(&mut self) -> Result<usize> {
        Ok(u32::from_le_bytes(self.take()?) as usize)
    }
    fn i32(&mut self) -> Result<i32> {
        Ok(i32::from_le_bytes(self.take()?))
    }
}

pub fn read(bytes: &[u8]) -> Result<Vec<Fitted>> {
    let mut r = Reader(bytes);
    let n = r.u32()?;
    (0..n)
        .map(|_| {
            let page = u16::from_le_bytes(r.take()?);
            let [row, slot, grid] = r.take()?;
            let contours = (0..r.u32()?)
                .map(|_| (0..r.u32()?).map(|_| Ok(Stored { at: GridPt { x: r.i32()?, y: r.i32()? }, kind: kind(r.take::<1>()?[0])? })).collect())
                .collect::<Result<_>>()?;
            let source = if grid & CUT != 0 { Source::Cut } else { Source::Original };
            Ok(Fitted { page, row, slot, source, fit: Fit { grid: Grid::from_code(grid & !CUT).context("grid code")?, contours } })
        })
        .collect()
}
