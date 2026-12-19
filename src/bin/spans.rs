//! Where stored points go: on-curve corners versus off-curve controls, and
//! how many controls each span between corners has.
//!
//! usage: spans FITS

use anyhow::{Context, Result};
use mushaf_glyphs::cache;
use mushaf_glyphs::grid::Grid;
use mushaf_glyphs::outline::Kind;
use std::collections::BTreeMap;

fn main() -> Result<()> {
    let fits = cache::read(&std::fs::read(std::env::args().nth(1).context("usage: spans FITS")?)?)?;
    let contours: Vec<_> = fits.iter().filter(|f| f.fit.grid != Grid::Units).flat_map(|f| f.fit.contours.iter()).collect();
    let on: usize = contours.iter().map(|c| c.iter().filter(|s| s.kind == Kind::On).count()).sum();
    let all: usize = contours.iter().map(|c| c.len()).sum();
    // Off-curve run lengths between on-curve points; all-off contours apart.
    let runs = contours.iter().fold(BTreeMap::<usize, usize>::new(), |mut h, c| {
        match c.iter().position(|s| s.kind == Kind::On) {
            None => *h.entry(usize::MAX).or_default() += c.len(),
            Some(i) => {
                let n = c.len();
                let lens = (1..=n).map(|k| c[(i + k) % n]).fold((Vec::new(), 0usize), |(mut v, run), s| if s.kind == Kind::On { v.push(run); (v, 0) } else { (v, run + 1) }).0;
                lens.into_iter().for_each(|l| *h.entry(l).or_default() += l);
            }
        }
        h
    });
    println!("{all} points: {on} on-curve ({:.1}%), {} off-curve", 100. * on as f64 / all as f64, all - on);
    runs.iter().for_each(|(l, pts)| println!("  run {}: {pts} off-curve points ({:.1}%)", if *l == usize::MAX { "closed".to_string() } else { l.to_string() }, 100. * *pts as f64 / all as f64));
    Ok(())
}
