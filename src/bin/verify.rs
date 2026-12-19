//! Reads an archive and judges every token it draws against the original
//! page fonts: same advances, same page scale, and an outline that passes.
//!
//! usage: verify ARCHIVE [judge keys]

use anyhow::{Context, Result, bail, ensure};
use mushaf_glyphs::archive;
use mushaf_glyphs::cli;
use mushaf_glyphs::judge::{FAR, Failure, Reference, Report};
use mushaf_glyphs::source::Book;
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
    let checks: Vec<(u16, u8, u8, Report)> = book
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
                    Ok((orig.number, row, slot, r.judge(&a.outline(t, scale), &limits)))
                })
                .collect::<Result<Vec<_>>>()
        })
        .collect::<Result<Vec<_>>>()?
        .into_iter()
        .flatten()
        .collect();
    let failing: Vec<(u16, u8, u8, Vec<Failure>)> =
        checks.iter().map(|&(p, r, s, report)| (p, r, s, report.failures(&limits))).filter(|c| !c.3.is_empty()).collect();
    println!(
        "{path} at {limits:?}: {} bytes, {} pages, {} tokens, {} library shapes; advances and scales identical; {} tokens pass, {} fail",
        std::fs::metadata(path)?.len(),
        a.pages.len(),
        checks.len(),
        a.library.len(),
        checks.len() - failing.len(),
        failing.len()
    );
    // Steps across letter connections, whatever the join limit. A crack
    // reads as `FAR`.
    let cracked = checks.iter().filter(|c| c.3.join_px >= FAR).count();
    let mut steps: Vec<f32> = checks.iter().map(|c| c.3.join_px).filter(|&j| j > 0. && j < FAR).collect();
    steps.sort_by(f32::total_cmp);
    let q = |f: f64| steps.get(((steps.len() as f64 - 1.) * f).round() as usize).copied().unwrap_or(0.);
    let over = |t: f32| steps.iter().filter(|&&j| j > t).count();
    println!(
        "  joins: {cracked} tokens with a crack; steps in the other {}: p50 {:.2} p90 {:.2} p99 {:.2} max {:.2} px; over 0.25/0.5/0.75/1 px: {} {} {} {}",
        steps.len(),
        q(0.5),
        q(0.9),
        q(0.99),
        q(1.),
        over(0.25),
        over(0.5),
        over(0.75),
        over(1.)
    );
    let mut ripples: Vec<f32> = checks.iter().map(|c| c.3.wobble_px).collect();
    ripples.sort_by(f32::total_cmp);
    let rq = |f: f64| ripples.get(((ripples.len() as f64 - 1.) * f).round() as usize).copied().unwrap_or(0.);
    let rover = |t: f32| ripples.iter().filter(|&&w| w > t).count();
    println!(
        "  wobble: p50 {:.2} p90 {:.2} p99 {:.2} max {:.2} px; over 0.1/0.2/0.3/0.5 px: {} {} {} {}",
        rq(0.5),
        rq(0.9),
        rq(0.99),
        rq(1.),
        rover(0.1),
        rover(0.2),
        rover(0.3),
        rover(0.5)
    );
    let mut wobbly: Vec<&(u16, u8, u8, Report)> = checks.iter().collect();
    wobbly.sort_by(|a, b| b.3.wobble_px.total_cmp(&a.3.wobble_px));
    wobbly.iter().take(5).for_each(|(p, r, s, report)| println!("  wobble {:.2} px at p{p} r{r} s{s}", report.wobble_px));
    let mut worst: Vec<&(u16, u8, u8, Report)> = checks.iter().filter(|c| c.3.join_px > 0.).collect();
    worst.sort_by(|a, b| b.3.join_px.total_cmp(&a.3.join_px));
    worst.iter().take(10).for_each(|(p, r, s, report)| println!("  join {:.2} px at p{p} r{r} s{s}", report.join_px));
    // Up to 30, spread over the book.
    let every = failing.len().div_ceil(30).max(1);
    failing.iter().step_by(every).for_each(|(p, r, s, f)| println!("  p{p} r{r} s{s}: {f:?}"));
    ensure!(failing.is_empty(), "some tokens fail the judge");
    Ok(())
}
