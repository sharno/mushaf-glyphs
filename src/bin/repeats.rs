//! How far apart are occurrences of the same text, by the judge? Each
//! occurrence is drawn with the first occurrence's original outline, moved
//! to align their ink centroids, and judged against its own original.
//!
//! usage: repeats TEXTS PER_TEXT [judge keys]
//! Uses the TEXTS most frequent texts, up to PER_TEXT occurrences each.

use anyhow::{Context, Result};
use mushaf_glyphs::cli;
use mushaf_glyphs::judge::Reference;
use mushaf_glyphs::outline::{Outline, Pt};
use mushaf_glyphs::source::{Book, Word};
use rayon::prelude::*;
use std::collections::HashMap;

fn centroid(o: &Outline, scale: f32) -> Pt {
    let pts: Vec<Pt> = o.flatten(scale, 0.1).into_iter().flatten().collect();
    pts.iter().fold(Pt::default(), |a, &p| a + p) * (1. / pts.len().max(1) as f32)
}

/// A word with its page scale.
type Scaled<'a> = (f32, &'a Word);

fn main() -> Result<()> {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let usage = "usage: repeats TEXTS PER_TEXT [judge keys]";
    let texts: usize = a.first().context(usage)?.parse()?;
    let per: usize = a.get(1).context(usage)?.parse()?;
    let (cli::Settings { limits, .. }, _) = cli::parse(&a[2..])?;
    let pages = Book::open(&Book::default_root())?.pages()?;
    let words: Vec<(f32, &Word)> = pages.iter().flat_map(|p| p.words.iter().map(move |w| (p.scale.0, w))).collect();
    let by_text = words.iter().fold(HashMap::<&str, Vec<(f32, &Word)>>::new(), |mut m, &(s, w)| {
        m.entry(&w.text).or_default().push((s, w));
        m
    });
    let mut top: Vec<_> = by_text.into_values().filter(|v| v.len() >= 2).collect();
    top.sort_by_key(|v| std::cmp::Reverse(v.len()));
    let pairs: Vec<(Scaled, Scaled)> = top.iter().take(texts).flat_map(|v| v[1..].iter().take(per).map(move |&b| (v[0], b))).collect();
    let rows: Vec<(f32, bool, bool, bool)> = pairs
        .par_iter()
        .map(|&((sa, wa), (sb, wb))| {
            let r = Reference::new(&wb.outline, mushaf_glyphs::source::Scale(sb)).expect("non-empty");
            // Move A's outline so its centroid lands on B's, in B's units.
            let d = (centroid(&wb.outline, sb) - centroid(&wa.outline, sa)) * (1. / sb);
            let cand = wa.outline.map(|p| p * (sa / sb) + d);
            let rep = r.judge(&cand, &limits);
            let f = rep.failures(&limits);
            use mushaf_glyphs::judge::Failure::*;
            (rep.shift_px, f.contains(&Stroke), f.contains(&Straightened), f.contains(&Topology))
        })
        .collect();
    let mut shifts: Vec<f32> = rows.iter().map(|r| r.0).collect();
    shifts.sort_by(f32::total_cmp);
    let q = |p: f32| shifts[((shifts.len() - 1) as f32 * p) as usize];
    println!("{} pairs: edge shift px p10 {:.2} p25 {:.2} p50 {:.2} p75 {:.2} p90 {:.2}", rows.len(), q(0.1), q(0.25), q(0.5), q(0.75), q(0.9));
    for t in [1., 2., 3., 4., 6.] {
        let within = rows.iter().filter(|r| r.0 <= t).count();
        let pass = rows.iter().filter(|r| r.0 <= t && !r.1 && !r.2 && !r.3).count();
        println!("  shift ≤ {t} px: {within} ({:.0}%), of which pass stroke, curve and topology: {pass} ({:.0}%)", 100. * within as f64 / rows.len() as f64, 100. * pass as f64 / rows.len() as f64);
    }
    Ok(())
}
