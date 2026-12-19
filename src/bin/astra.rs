//! Judges another archive (a QGR3 file read through `mushaf-glyphs-reader`) against
//! the original page fonts with this project's yardstick.
//!
//! usage: astra ARCHIVE

use anyhow::{Context, Result, ensure};
use mushaf_glyphs::judge::{Failure, LIMITS, Reference};
use mushaf_glyphs::outline::{Collector, Outline};
use mushaf_glyphs::source::Book;
use mushaf_glyphs_reader::{Piece, Row};
use rayon::prelude::*;
use tiny_skia::PathSegment;
use ttf_parser::OutlineBuilder;

fn outline(path: &tiny_skia::Path) -> Result<Outline> {
    let pen = path.segments().fold(Collector::new(), |mut pen, s| {
        match s {
            PathSegment::MoveTo(p) => pen.move_to(p.x, p.y),
            PathSegment::LineTo(p) => pen.line_to(p.x, p.y),
            PathSegment::QuadTo(a, p) => pen.quad_to(a.x, a.y, p.x, p.y),
            PathSegment::CubicTo(a, b, p) => pen.curve_to(a.x, a.y, b.x, b.y, p.x, p.y),
            PathSegment::Close => pen.close(),
        }
        pen
    });
    ensure!(!pen.cubic, "cubic segment");
    Ok(Outline(pen.contours))
}

/// (page, is word, report failures, shift px)
type Check = (u16, bool, Vec<Failure>, f32);

fn main() -> Result<()> {
    let path = std::env::args().nth(1).context("usage: astra ARCHIVE")?;
    let theirs = mushaf_glyphs_reader::Book::open(&path)?;
    let book = Book::open(&Book::default_root())?.pages()?;
    let checks: Vec<Check> = book
        .par_iter()
        .map(|orig| {
            let page = theirs.page(orig.number)?;
            // One path per heading, basmala and token, in row order. Only
            // tokens are judged: Some(is word) marks them.
            let kinds = page.layout.rows.iter().flat_map(|row| match row {
                Row::Heading(_) | Row::Basmala => vec![None],
                Row::Text(es) => es.iter().map(|e| Some(matches!(e.piece, Piece::Word(..)))).collect(),
            });
            ensure!(kinds.clone().count() == page.paths.len(), "page {}: path count differs", orig.number);
            let drawn: Vec<(bool, &tiny_skia::Path)> =
                kinds.zip(&page.paths).filter_map(|(k, p)| k.map(|w| (w, p))).collect();
            let tokens = orig.tokens();
            ensure!(drawn.len() == tokens.len(), "page {}: token count differs", orig.number);
            drawn
                .par_iter()
                .zip(&tokens)
                .map(|(&(word, p), o)| {
                    let r = Reference::new(o.outline(), orig.scale).context("empty token")?;
                    let report = r.judge(&outline(p)?, &LIMITS);
                    Ok((orig.number, word, report.failures(&LIMITS), report.shift_px))
                })
                .collect::<Result<Vec<_>>>()
        })
        .collect::<Result<Vec<_>>>()?
        .into_iter()
        .flatten()
        .collect();
    let words: Vec<&Check> = checks.iter().filter(|c| c.1).collect();
    let failing = |kind: Option<Failure>| {
        words
            .iter()
            .filter(|c| kind.map_or(!c.2.is_empty(), |k| c.2.contains(&k)))
            .count()
    };
    let mut shifts: Vec<f32> = words.iter().map(|c| c.3).collect();
    shifts.sort_by(f32::total_cmp);
    let at = |q: f32| shifts[((shifts.len() - 1) as f32 * q) as usize];
    println!("{path}: {} words, {} fail any check", words.len(), failing(None));
    [Failure::Shift, Failure::Stroke, Failure::Straightened, Failure::Topology]
        .into_iter()
        .for_each(|k| println!("  {k:?}: {}", failing(Some(k))));
    println!(
        "  word shift px: p50 {:.2} p90 {:.2} p99 {:.2} max {:.2} (capped at 6)",
        at(0.5),
        at(0.9),
        at(0.99),
        at(1.)
    );
    Ok(())
}
