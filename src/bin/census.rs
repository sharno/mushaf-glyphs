//! Where the original's points go: contours binned by display size.
//!
//! usage: census [BOOK]

use anyhow::Result;
use mushaf_glyphs::outline::Outline;
use mushaf_glyphs::source::Book;
use std::collections::HashMap;

fn main() -> Result<()> {
    let root = std::env::args().nth(1).map_or_else(Book::default_root, Into::into);
    let pages = Book::open(&root)?.pages()?;
    const BINS: [f32; 6] = [3., 6., 12., 24., 48., f32::INFINITY];
    let mut count = [0usize; 6];
    let mut points = [0usize; 6];
    let mut texts: HashMap<&str, usize> = HashMap::new();
    let mut words = 0;
    for page in &pages {
        for w in &page.words {
            words += 1;
            *texts.entry(&w.text).or_default() += 1;
            for c in &w.outline.0 {
                let b = Outline(vec![c.clone()]).bounds().expect("non-empty contour");
                let size = b.width().max(b.height()) * page.scale.0;
                let k = BINS.iter().position(|&lim| size < lim).expect("last bin is open");
                count[k] += 1;
                points[k] += c.points();
            }
        }
    }
    let (tc, tp): (usize, usize) = (count.iter().sum(), points.iter().sum());
    println!("{words} words, {} distinct texts, {tc} contours, {tp} points\n", texts.len());
    println!("| Contour size (px, longer side) | Contours | Share | Points | Share | Points per contour |");
    println!("| --- | ---: | ---: | ---: | ---: | ---: |");
    let mut lo = 0.;
    for k in 0..6 {
        println!(
            "| {lo}–{} | {} | {:.1}% | {} | {:.1}% | {:.0} |",
            BINS[k],
            count[k],
            100. * count[k] as f64 / tc as f64,
            points[k],
            100. * points[k] as f64 / tp as f64,
            points[k] as f64 / count[k].max(1) as f64
        );
        lo = BINS[k];
    }
    let mut freq: Vec<(usize, &str)> = texts.iter().map(|(t, n)| (*n, *t)).collect();
    freq.sort_by(|a, b| b.cmp(a));
    let once = freq.iter().filter(|(n, _)| *n == 1).count();
    println!("\ntexts seen once: {once}; top 10: {:?}", &freq[..10]);
    let covered = |k: usize| freq.iter().take(k).map(|(n, _)| n).sum::<usize>() as f64 / words as f64;
    println!(
        "occurrences covered by the top 100 / 1,000 / 5,000 texts: {:.1}% / {:.1}% / {:.1}%",
        100. * covered(100),
        100. * covered(1000),
        100. * covered(5000)
    );
    Ok(())
}
