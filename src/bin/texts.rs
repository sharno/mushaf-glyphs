//! How alike are occurrences of the same text? Against each text's first
//! occurrence: contour counts, and how far each contour's size is from the
//! nearest-sized contour of the first. Also the spread of page scales, which
//! would make equal font shapes differ on screen.

use anyhow::Result;
use mushaf_glyphs::outline::Outline;
use mushaf_glyphs::source::Book;
use std::collections::HashMap;

/// Width and height of each contour, font units.
fn sizes(o: &Outline) -> Vec<(f32, f32)> {
    o.0.iter()
        .filter_map(|c| Outline(vec![c.clone()]).bounds())
        .map(|b| (b.width(), b.height()))
        .collect()
}

fn main() -> Result<()> {
    let pages = Book::open(&Book::default_root())?.pages()?;
    let mut scales: Vec<f32> = pages.iter().map(|p| p.scale.0).collect();
    scales.sort_by(f32::total_cmp);
    let q = |v: &[f32], p: f32| v[((v.len() - 1) as f32 * p) as usize];
    println!("page scale px/unit: min {:.5} p10 {:.5} p50 {:.5} p90 {:.5} max {:.5}", scales[0], q(&scales, 0.1), q(&scales, 0.5), q(&scales, 0.9), scales[scales.len() - 1]);

    let words: Vec<_> = pages.iter().flat_map(|p| p.words.iter().map(move |w| (p.scale.0, w))).collect();
    let first: HashMap<&str, usize> = words.iter().enumerate().rev().map(|(i, (_, w))| (w.text.as_str(), i)).collect();
    let repeats: Vec<(f32, &Outline, &Outline)> = words
        .iter()
        .enumerate()
        .filter(|(i, (_, w))| first[w.text.as_str()] != *i)
        .map(|(_, (s, w))| (*s, &words[first[w.text.as_str()]].1.outline, &w.outline))
        .collect();
    let same_count: Vec<_> = repeats.iter().filter(|(_, a, b)| a.0.len() == b.0.len()).collect();
    // Per contour: px change of the larger side against the nearest-sized
    // contour of the first occurrence.
    let changes: Vec<Vec<f32>> = same_count
        .iter()
        .map(|(s, a, b)| {
            let (a, b) = (sizes(a), sizes(b));
            b.iter().map(|y| a.iter().map(|x| (x.0 - y.0).abs().max((x.1 - y.1).abs())).fold(f32::MAX, f32::min) * s).collect()
        })
        .collect();
    let close = changes.iter().filter(|c| c.iter().all(|d| *d < 1.)).count();
    let mut all: Vec<f32> = changes.into_iter().flatten().collect();
    all.sort_by(f32::total_cmp);
    println!(
        "{} words, {} repeat an earlier text; {} with the same contour count, {close} of them with every contour within 1 px; contour size change px p50 {:.2} p90 {:.2} p99 {:.2}",
        words.len(),
        repeats.len(),
        same_count.len(),
        q(&all, 0.5),
        q(&all, 0.9),
        q(&all, 0.99)
    );
    Ok(())
}
