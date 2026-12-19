//! Reads an archive and judges every token it draws against the original
//! page fonts: same advances, same page scale, and an outline that passes.
//!
//! usage: verify ARCHIVE [judge keys]

use anyhow::{Context, Result, bail, ensure};
use mushaf_parts::archive;
use mushaf_parts::cli;
use mushaf_parts::judge::{Failure, Reference};
use mushaf_parts::source::Book;
use rayon::prelude::*;

fn main() -> Result<()> {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let (path, keys) = a.split_first().context("usage: verify ARCHIVE [judge keys]")?;
    let (cli::Settings { limits, .. }, unknown) = cli::parse(keys)?;
    if let Some((k, _)) = unknown.first() {
        bail!("unknown key {k}");
    }
    let a = archive::unpack(&std::fs::read(path)?)?;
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
                    Ok((orig.number, row, slot, r.judge(&a.outline(t, scale), &limits).failures(&limits)))
                })
                .collect::<Result<Vec<_>>>()
        })
        .collect::<Result<Vec<_>>>()?
        .into_iter()
        .flatten()
        .collect();
    let failing: Vec<_> = checks.iter().filter(|c| !c.3.is_empty()).collect();
    println!(
        "{path} at {limits:?}: {} bytes, {} pages, {} tokens, {} library shapes; advances and scales identical; {} tokens pass, {} fail",
        std::fs::metadata(path)?.len(),
        a.pages.len(),
        checks.len(),
        a.library.len(),
        checks.len() - failing.len(),
        failing.len()
    );
    // Up to 30, spread over the book.
    let every = failing.len().div_ceil(30).max(1);
    failing.iter().step_by(every).for_each(|(p, r, s, f)| println!("  p{p} r{r} s{s}: {f:?}"));
    ensure!(failing.is_empty(), "some tokens fail the judge");
    Ok(())
}
