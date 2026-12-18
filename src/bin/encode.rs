//! Refits every token the page fonts draw (words and verse markers) and
//! caches the passing fits for the archive steps.
//!
//! usage: encode OUT_FILE [original]
//! With `original`, stores every token's exact original points instead of
//! refitting: a baseline for the coder alone.

use anyhow::{Context, Result, bail, ensure};
use mushaf_parts::cache::{self, Fitted};
use mushaf_parts::fit::{Encoded, PARAMS, encode, original};
use mushaf_parts::grid::Grid;
use mushaf_parts::judge::{LIMITS, Reference};
use mushaf_parts::source::Book;
use rayon::prelude::*;
use std::time::Instant;

enum Mode {
    Refit,
    Original,
}

fn main() -> Result<()> {
    let usage = "usage: encode OUT_FILE [original]";
    let out = std::env::args().nth(1).context(usage)?;
    let mode = match std::env::args().nth(2).as_deref() {
        None => Mode::Refit,
        Some("original") => Mode::Original,
        Some(_) => bail!(usage),
    };
    let t = Instant::now();
    let pages = Book::open(&Book::default_root())?.pages()?;
    let tokens: Vec<_> = pages.iter().flat_map(|p| p.tokens().into_iter().map(move |t| (p, t))).collect();
    eprintln!("{} tokens loaded in {:.1?}", tokens.len(), t.elapsed());
    let fitted: Vec<(Fitted, bool, usize)> = tokens
        .par_iter()
        .map(|&(p, t)| {
            let r = Reference::new(t.outline(), p.scale).context("empty token")?;
            let e = match mode {
                Mode::Refit => encode(t.outline(), &r, &LIMITS, &PARAMS),
                Mode::Original => {
                    let fit = original(t.outline());
                    Encoded { report: r.judge(&fit.outline(PARAMS.base, p.scale.0), &LIMITS), fit, attempt: 1 }
                }
            };
            let (row, slot) = t.place();
            Ok((Fitted { page: p.number, row, slot, fit: e.fit }, e.report.passes(&LIMITS), t.outline().points()))
        })
        .collect::<Result<_>>()?;
    let failing: Vec<_> = fitted.iter().filter(|f| !f.1).map(|f| (f.0.page, f.0.row, f.0.slot)).collect();
    let before: usize = fitted.iter().map(|f| f.2).sum();
    let after: usize = fitted.iter().map(|f| f.0.fit.points()).sum();
    println!(
        "{} tokens in {:.1?}: points {before} → {after} ({:.1}%), {} kept original, {} failing {:?}",
        fitted.len(),
        t.elapsed(),
        100. * after as f64 / before as f64,
        fitted.iter().filter(|f| f.0.fit.grid == Grid::Units).count(),
        failing.len(),
        &failing[..failing.len().min(20)]
    );
    let all: Vec<Fitted> = fitted.into_iter().map(|f| f.0).collect();
    std::fs::write(&out, cache::write(&all))?;
    ensure!(failing.is_empty(), "every token must pass the judge");
    Ok(())
}
