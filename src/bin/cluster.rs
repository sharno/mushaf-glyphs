//! How many distinct pieces the book needs when a piece may only be moved:
//! greedy leader clustering by two-way outline distance after aligning
//! centroids. An estimate of sharing; the yardstick has the final word.
//!
//! usage: cluster STRIDE THRESHOLD_PX [BOOK]

use anyhow::{Context, Result};
use mushaf_glyphs::outline::Pt;
use mushaf_glyphs::piece::pieces;
use mushaf_glyphs::source::Book;
use rayon::prelude::*;
use std::collections::HashMap;

struct Item {
    size: f32,
    w: i32,
    h: i32,
    points: usize,
    /// Samples every 0.25 px, centroid at the origin.
    samples: Vec<Pt>,
    /// Polylines, centroid at the origin.
    lines: Vec<Vec<Pt>>,
}

fn dist_to(lines: &[Vec<Pt>], p: Pt) -> f32 {
    lines
        .iter()
        .flat_map(|l| l.windows(2))
        .map(|w| {
            let d = w[1] - w[0];
            let t = ((p - w[0]).dot(d) / d.dot(d).max(1e-12)).clamp(0., 1.);
            (w[0] + d * t - p).len()
        })
        .fold(f32::INFINITY, f32::min)
}
fn within(a: &Item, b: &Item, t: f32) -> bool {
    a.samples.iter().all(|&p| dist_to(&b.lines, p) <= t) && b.samples.iter().all(|&p| dist_to(&a.lines, p) <= t)
}

fn main() -> Result<()> {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let stride: u16 = a.first().context("usage: cluster STRIDE THRESHOLD_PX")?.parse()?;
    let t: f32 = a.get(1).context("threshold")?.parse()?;
    let root = a.get(2).map_or_else(Book::default_root, Into::into);
    let book = Book::open(&root)?;
    let pages: Vec<_> = (1..=604u16)
        .step_by(stride as usize)
        .collect::<Vec<_>>()
        .into_par_iter()
        .map(|n| book.page(n))
        .collect::<Result<_>>()?;
    let mut items: Vec<Item> = pages
        .par_iter()
        .flat_map_iter(|pg| {
            let only = std::env::var("TEXT").ok();
            pg.words.iter().filter(move |w| only.as_ref().is_none_or(|t| &w.text == t)).flat_map(move |w| {
                pieces(&w.outline).into_iter().map(move |p| {
                    let o = p.outline(&w.outline);
                    let b = o.bounds().expect("non-empty");
                    let lines = o.flatten(pg.scale.0, 0.02);
                    let all: Vec<Pt> = lines.iter().flat_map(|l| l.windows(2)).flat_map(|s| {
                        let n = ((s[1] - s[0]).len() / 0.25).ceil().max(1.) as usize;
                        (0..n).map(move |i| s[0] + (s[1] - s[0]) * (i as f32 / n as f32))
                    }).collect();
                    let c = all.iter().fold(Pt::default(), |a, &p| a + p) * (1. / all.len() as f32);
                    let s = pg.scale.0;
                    Item {
                        size: b.width().max(b.height()) * s,
                        w: (b.width() * s).round() as i32,
                        h: (b.height() * s).round() as i32,
                        points: o.points(),
                        samples: all.iter().map(|&p| p - c).collect(),
                        lines: lines.into_iter().map(|l| l.into_iter().map(|p| p - c).collect()).collect(),
                    }
                })
            })
        })
        .collect();
    items.sort_by_key(|i| (i.w, i.h));
    eprintln!("{} pages, {} pieces", pages.len(), items.len());

    // leaders per (w, h) bucket; a match needs |Δw|, |Δh| ≤ 2t, so check neighbours.
    let mut leaders: HashMap<(i32, i32), Vec<usize>> = HashMap::new();
    let mut members: Vec<usize> = Vec::new(); // members per leader index in `leader_ids`
    let mut leader_ids: Vec<usize> = Vec::new();
    let reach = (2. * t).ceil() as i32;
    for (i, it) in items.iter().enumerate() {
        let near: Vec<usize> = (-reach..=reach)
            .flat_map(|dw| (-reach..=reach).map(move |dh| (it.w + dw, it.h + dh)))
            .filter_map(|k| leaders.get(&k))
            .flatten()
            .copied()
            .collect();
        match near.par_iter().find_first(|&&l| within(&items[leader_ids[l]], it, t)) {
            Some(&l) => members[l] += 1,
            None => {
                leaders.entry((it.w, it.h)).or_default().push(leader_ids.len());
                leader_ids.push(i);
                members.push(1);
            }
        }
    }
    const BINS: [f32; 4] = [12., 24., 48., f32::INFINITY];
    println!("threshold {t} px, every {stride}th page: {} pieces → {} shapes", items.len(), leader_ids.len());
    println!("| Piece size px | Pieces | Shapes | Shared pieces | Points now | Points with one copy per shape |");
    println!("| --- | ---: | ---: | ---: | ---: | ---: |");
    let mut lo = 0.;
    for hi in BINS {
        let inbin = |i: usize| items[i].size >= lo && items[i].size < hi;
        let pieces = (0..items.len()).filter(|&i| inbin(i)).count();
        let shapes: Vec<usize> = (0..leader_ids.len()).filter(|&l| inbin(leader_ids[l])).collect();
        let shared: usize = shapes.iter().filter(|&&l| members[l] > 1).map(|&l| members[l]).sum();
        let now: usize = (0..items.len()).filter(|&i| inbin(i)).map(|i| items[i].points).sum();
        let once: usize = shapes.iter().map(|&l| items[leader_ids[l]].points).sum();
        println!("| {lo}–{hi} | {pieces} | {} | {shared} | {now} | {once} |", shapes.len());
        lo = hi;
    }
    Ok(())
}
