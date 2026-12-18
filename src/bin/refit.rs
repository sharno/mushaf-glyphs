//! Refits every word with smooth quadratic chains, judges each against its
//! original, tightens on failure and keeps the original as the last resort.
//!
//! usage: refit STRIDE [key=value ...]
//! keys: share min max rounds smooth length base snap prune limits=strict|loose

use anyhow::{Context, Result};
use mushaf_parts::fit::{ATTEMPTS, Encoded, PARAMS, Params, encode};
use mushaf_parts::grid::{Grid, GridPt};
use mushaf_parts::judge::{LIMITS, LOOSE, Limits, Reference};
use mushaf_parts::source::Book;
use rayon::prelude::*;
use std::collections::HashMap;
use std::time::Instant;

fn parse(a: &[String]) -> Result<(Params, Limits)> {
    a.iter().try_fold((PARAMS, LIMITS), |(p, l), kv| {
        let (k, v) = kv.split_once('=').context("key=value")?;
        let p = match k {
            "limits" => {
                return Ok((p, match v {
                    "strict" => LIMITS,
                    "loose" => LOOSE,
                    _ => anyhow::bail!("limits is strict or loose"),
                }));
            }
            "share" => Params { width_share: v.parse()?, ..p },
            "min" => Params { min_tol: v.parse()?, ..p },
            "max" => Params { max_tol: v.parse()?, ..p },
            "rounds" => Params { rounds: v.parse()?, ..p },
            "smooth" => Params { smooth: v.parse()?, ..p },
            "length" => Params { length_weight: v.parse()?, ..p },
            "base" => Params { base: v.parse()?, ..p },
            "snap" => Params { snap_share: v.parse()?, ..p },
            "prune" => Params { prune: v.parse()?, ..p },
            _ => anyhow::bail!("unknown key {k}"),
        };
        Ok((p, l))
    })
}

/// Order-0 entropy in bits of a sequence of symbols.
fn bits<K: std::hash::Hash + Eq>(xs: impl Iterator<Item = K>) -> f64 {
    let counts = xs.fold(HashMap::<K, f64>::new(), |mut h, x| {
        *h.entry(x).or_default() += 1.;
        h
    });
    let n: f64 = counts.values().sum();
    counts.values().map(|c| -c * (c / n).log2()).sum()
}

fn main() -> Result<()> {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let stride: usize = a.first().context("usage: refit STRIDE")?.parse()?;
    let (p, limits) = parse(&a[1..])?;
    eprintln!("{p:?} {limits:?}");
    let book = Book::open(&Book::default_root())?;
    let t = Instant::now();
    let pages: Vec<_> = (1..=604u16).step_by(stride).collect::<Vec<_>>().into_par_iter().map(|n| book.page(n)).collect::<Result<_>>()?;
    let words: Vec<_> = pages.iter().flat_map(|p| p.words.iter().map(move |w| (p.scale, w))).collect();
    let out: Vec<(usize, Encoded)> = words
        .par_iter()
        .map(|&(scale, w)| {
            let r = Reference::new(&w.outline, scale).expect("non-empty");
            let t = Instant::now();
            let e = encode(&w.outline, &r, &limits, &p);
            if t.elapsed().as_secs_f32() > 5. {
                eprintln!("slow: p{} r{} s{} {:.1?}", w.page, w.row, w.slot, t.elapsed());
            }
            (w.outline.points(), e)
        })
        .collect();
    eprintln!("{} words in {:.1?}", out.len(), t.elapsed());
    let orig: usize = out.iter().map(|o| o.0).sum();
    let fit: usize = out.iter().map(|o| o.1.fit.points()).sum();
    println!("every {stride}th page: {} words, points {orig} → {fit} ({:.1}%)", out.len(), 100. * fit as f64 / orig as f64);
    for g in Grid::ALL {
        let tries: Vec<String> = (1..=ATTEMPTS)
            .map(|k| format!("{k}: {}", out.iter().filter(|o| o.1.fit.grid == g && o.1.attempt == k).count()))
            .collect();
        println!("  {g:?}: passed on attempt {}", tries.join(", "));
    }
    println!("  kept original: {}", out.iter().filter(|o| o.1.fit.grid == Grid::Units).count());
    println!("  failing after all: {}", out.iter().filter(|o| !o.1.report.passes(&limits)).count());
    // Order-0 entropy of the point deltas: a plain coder's cost, before any
    // prediction from neighbouring points.
    let deltas: Vec<(i32, i32, mushaf_parts::outline::Kind)> = out
        .iter()
        .flat_map(|o| {
            o.1.fit.contours.iter().flatten().scan(GridPt::default(), |prev, s| {
                let d = s.at - *prev;
                *prev = s.at;
                Some((d.x, d.y, s.kind))
            }).collect::<Vec<_>>()
        })
        .collect();
    let total = bits(deltas.iter().map(|d| d.0)) + bits(deltas.iter().map(|d| d.1)) + bits(deltas.iter().map(|d| d.2));
    let n = deltas.len() as f64;
    println!(
        "  stored points {n}: {:.2} bits each; whole book ≈ {:.2} MB of outlines at this rate",
        total / n,
        total / 8. * 77433. / out.len() as f64 / 1e6
    );
    Ok(())
}
