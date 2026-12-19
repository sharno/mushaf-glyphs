//! Refits every token the page fonts draw (words and verse markers) and
//! caches the passing fits for the archive steps.
//!
//! usage: encode OUT_FILE [original] [judge and fitter keys]
//! With `original`, stores every token's exact original points instead of
//! refitting: a baseline for the coder alone.

use anyhow::{Context, Result, bail, ensure};
use mushaf_glyphs::cache::{self, Fitted, Source};
use mushaf_glyphs::cut::letters;
use mushaf_glyphs::cli;
use mushaf_glyphs::fit::{Encoded, encode, original};
use mushaf_glyphs::grid::Grid;
use mushaf_glyphs::judge::Reference;
use mushaf_glyphs::source::Book;
use rayon::prelude::*;
use std::time::Instant;

#[derive(Clone, Copy)]
enum Mode {
    Refit,
    Original,
}

fn main() -> Result<()> {
    let usage = "usage: encode OUT_FILE [original] [judge and fitter keys]";
    let a: Vec<String> = std::env::args().skip(1).collect();
    let (out, rest) = a.split_first().context(usage)?;
    let (mode, keys) = match rest.split_first() {
        Some((m, keys)) if m == "original" => (Mode::Original, keys),
        _ => (Mode::Refit, rest),
    };
    let (cli::Settings { limits, params, cut }, unknown) = cli::parse(keys)?;
    if let Some((k, _)) = unknown.first() {
        bail!("unknown key {k}; {usage}");
    }
    eprintln!("{limits:?} {params:?} {cut:?}");
    let t = Instant::now();
    let pages = Book::open(&Book::default_root())?.pages()?;
    let tokens: Vec<_> = pages.iter().flat_map(|p| p.tokens().into_iter().map(move |t| (p, t))).collect();
    eprintln!("{} tokens loaded in {:.1?}", tokens.len(), t.elapsed());
    let fitted: Vec<(Fitted, bool, usize)> = tokens
        .par_iter()
        .map(|&(p, t)| {
            let r = Reference::new(t.outline(), p.scale).context("empty token")?;
            let whole = || (Source::Original, encode(t.outline(), &r, &limits, &params));
            // A cut fit that needs the exact points, or fails, is worse than
            // the uncut one.
            let (source, e) = match (mode, cut) {
                (Mode::Refit, None) => whole(),
                (Mode::Refit, Some(c)) => {
                    let e = encode(&letters(t.outline(), p.scale.0, &c), &r, &limits, &params);
                    if e.report.passes(&limits) && e.fit.grid != Grid::Units { (Source::Cut, e) } else { whole() }
                }
                (Mode::Original, _) => {
                    let fit = original(t.outline());
                    (Source::Original, Encoded { report: r.judge(&fit.outline(params.base, p.scale.0), &limits), fit, attempt: 1 })
                }
            };
            let (row, slot) = t.place();
            Ok((Fitted { page: p.number, row, slot, source, fit: e.fit }, e.report.passes(&limits), t.outline().points()))
        })
        .collect::<Result<_>>()?;
    let failing: Vec<_> = fitted.iter().filter(|f| !f.1).map(|f| (f.0.page, f.0.row, f.0.slot)).collect();
    let before: usize = fitted.iter().map(|f| f.2).sum();
    let after: usize = fitted.iter().map(|f| f.0.fit.points()).sum();
    println!(
        "{} tokens in {:.1?} ({} cut): points {before} → {after} ({:.1}%), {} kept original, {} failing {:?}",
        fitted.len(),
        t.elapsed(),
        fitted.iter().filter(|f| f.0.source == Source::Cut).count(),
        100. * after as f64 / before as f64,
        fitted.iter().filter(|f| f.0.fit.grid == Grid::Units).count(),
        failing.len(),
        &failing[..failing.len().min(20)]
    );
    let all: Vec<Fitted> = fitted.into_iter().map(|f| f.0).collect();
    std::fs::write(out, cache::write(&all))?;
    ensure!(failing.is_empty(), "every token must pass the judge");
    Ok(())
}
