//! How much the use fields of an archive could shrink: order-0 entropies of
//! use ids, of ids given the previous use's id, and of x steps under two
//! predictions. Estimates only; the archive's real costs come from `pack`.
//!
//! usage: stats ARCHIVE

use anyhow::{Context, Result};
use mushaf_glyphs::archive::{self, Entry, Use};
use std::collections::HashMap;
use std::hash::Hash;

/// Order-0 entropy of the values, in bytes.
fn entropy<T: Eq + Hash>(vs: impl Iterator<Item = T>) -> f64 {
    let counts = vs.fold(HashMap::<T, usize>::new(), |mut m, v| {
        *m.entry(v).or_default() += 1;
        m
    });
    let n = counts.values().sum::<usize>() as f64;
    counts.values().map(|&c| -(c as f64) * (c as f64 / n).log2()).sum::<f64>() / 8.
}

/// The shape's left and right ends in coarse steps from its anchor.
fn span(e: &Entry) -> (i32, i32) {
    e.contours.iter().flatten().fold((i32::MAX, i32::MIN), |(lo, hi), s| (lo.min(s.at.x), hi.max(s.at.x)))
}

fn main() -> Result<()> {
    let path = std::env::args().nth(1).context("usage: stats ARCHIVE")?;
    let a = archive::unpack(&std::fs::read(&path)?)?;
    let spans: Vec<(i32, i32)> = a.library.iter().map(span).collect();
    let tokens: Vec<&[Use]> = a.pages.iter().flat_map(|p| &p.tokens).map(|t| t.shape.uses()).filter(|u| !u.is_empty()).collect();
    let pairs: Vec<(&Use, &Use)> = tokens.iter().flat_map(|us| us.windows(2).map(|w| (&w[0], &w[1]))).collect();
    let n: usize = tokens.iter().map(|u| u.len()).sum();
    println!("{n} uses in {} tokens, {} shapes", tokens.len(), a.library.len());
    println!("ids, order 0: {:.0} bytes", entropy(tokens.iter().flat_map(|u| u.iter().map(|u| u.id))));
    println!(
        "ids given previous id (first by itself): {:.0} bytes",
        entropy(tokens.iter().map(|u| (u32::MAX, u[0].id))) + entropy(pairs.iter().map(|(a, b)| (a.id, b.id))) - entropy(pairs.iter().map(|(a, _)| a.id))
    );
    println!("x steps, from previous anchor: {:.0} bytes", entropy(pairs.iter().map(|(a, b)| a.at.x - b.at.x)));
    // Joined letters touch: the next shape's right end sits at the previous
    // shape's left end.
    let touch = |(a, b): &(&Use, &Use)| (a.at.x + spans[a.id as usize].0) - (b.at.x + spans[b.id as usize].1);
    println!("x steps, next right end to previous left end: {:.0} bytes", entropy(pairs.iter().map(touch)));
    println!("y from anchor: {:.0} bytes", entropy(tokens.iter().flat_map(|u| u.iter().map(|u| u.at.y - a.library[u.id as usize].anchor.y))));
    let dy = |u: &Use| u.at.y - a.library[u.id as usize].anchor.y;
    println!("y: first from anchor, then its offset from anchor less the previous one's: {:.0} bytes", entropy(tokens.iter().map(|u| dy(&u[0]))) + entropy(pairs.iter().map(|(a, b)| dy(b) - dy(a))));
    println!("y: first from anchor, then from previous y: {:.0} bytes", entropy(tokens.iter().map(|u| dy(&u[0]))) + entropy(pairs.iter().map(|(a, b)| b.at.y - a.at.y)));
    // A shape's class: its width in 4 px steps (capped) and whether its
    // anchor sits above, on or below the line, in 8 px bands.
    let class = |id: u32| {
        let (lo, hi) = spans[id as usize];
        (((hi - lo) / 16).min(3), (a.library[id as usize].anchor.y / 32).clamp(-3, 3))
    };
    type Class = (i32, i32);
    let given = |pairs: &[(Class, i32)]| entropy(pairs.iter().copied()) - entropy(pairs.iter().map(|p| p.0));
    let ys: Vec<(Class, i32)> = tokens.iter().flat_map(|u| u.iter().map(|u| (class(u.id), dy(u)))).collect();
    println!("y from anchor given the shape's class: {:.0} bytes", given(&ys));
    let xs: Vec<((Class, Class), i32)> = pairs.iter().map(|(a, b)| ((class(a.id), class(b.id)), a.at.x - b.at.x)).collect();
    println!(
        "x steps given both shapes' classes: {:.0} bytes",
        entropy(xs.iter().copied()) - entropy(xs.iter().map(|p| p.0))
    );
    let anchors: Vec<i32> = a.library.iter().map(|e| e.anchor.y).collect();
    println!("anchor y range {:?}..{:?}", anchors.iter().min(), anchors.iter().max());
    Ok(())
}
