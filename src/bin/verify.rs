//! Reads an archive and judges every token it draws against the original
//! page fonts: same advances, same page scale, and an outline that passes.
//!
//! usage: verify ARCHIVE

use anyhow::{Context, Result, ensure};
use mushaf_parts::archive;
use mushaf_parts::judge::{Failure, LIMITS, Reference};
use mushaf_parts::source::Book;
use rayon::prelude::*;

fn main() -> Result<()> {
    let path = std::env::args().nth(1).context("usage: verify ARCHIVE")?;
    let a = archive::unpack(&std::fs::read(&path)?)?;
    let book = Book::open(&Book::default_root())?.pages()?;
    let checks: Vec<(u16, u8, u8, Vec<Failure>)> = book
        .par_iter()
        .zip(&a.pages)
        .map(|(orig, page)| {
            let scale = a.scale(orig.number, page);
            ensure!(scale == orig.scale, "page {}: scale {scale:?} ≠ {:?}", orig.number, orig.scale);
            ensure!(page.rows == orig.rows, "page {}: rows differ", orig.number);
            let tokens = orig.tokens();
            ensure!(tokens.len() == page.tokens.len(), "page {}: token count differs", orig.number);
            tokens
                .par_iter()
                .zip(&page.tokens)
                .map(|(o, t)| {
                    let (row, slot) = o.place();
                    ensure!(t.advance as f32 == o.advance(), "p{} r{row} s{slot}: advance differs", orig.number);
                    let r = Reference::new(o.outline(), scale).context("empty token")?;
                    Ok((orig.number, row, slot, r.judge(&a.outline(t, scale), &LIMITS).failures(&LIMITS)))
                })
                .collect::<Result<Vec<_>>>()
        })
        .collect::<Result<Vec<_>>>()?
        .into_iter()
        .flatten()
        .collect();
    let failing: Vec<_> = checks.iter().filter(|c| !c.3.is_empty()).collect();
    println!(
        "{path}: {} bytes, {} pages, {} tokens, {} library shapes; advances and scales identical; {} tokens pass, {} fail",
        std::fs::metadata(&path)?.len(),
        a.pages.len(),
        checks.len(),
        a.library.len(),
        checks.len() - failing.len(),
        failing.len()
    );
    failing.iter().take(20).for_each(|(p, r, s, f)| println!("  p{p} r{r} s{s}: {f:?}"));
    ensure!(failing.is_empty(), "some tokens fail the judge");
    Ok(())
}
