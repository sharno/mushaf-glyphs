//! Runs the yardstick over every word of the book with edits whose answer is
//! known, to measure its false alarms and misses on real calligraphy.
//!
//! usage: selftest [BOOK]

use anyhow::Result;
use mushaf_glyphs::judge::{Failure, LIMITS, Reference, Report};
use mushaf_glyphs::outline::{Outline, Pt};
use mushaf_glyphs::source::{Book, Scale, Word};
use rayon::prelude::*;
use std::time::Instant;

type Edit = (&'static str, fn(&Outline, Scale) -> Outline, bool);

fn px(s: Scale, x: f32, y: f32) -> Pt {
    Pt::new(x / s.0, y / s.0)
}
const EDITS: [Edit; 5] = [
    ("identity", |o, _| o.clone(), true),
    ("move 0.5,0.5 px", |o, s| o.translate(px(s, 0.5, 0.5)), true),
    ("move 0.9,0 px", |o, s| o.translate(px(s, 0.9, 0.)), true),
    ("move 1.5,0 px", |o, s| o.translate(px(s, 1.5, 0.)), false),
    ("move 0,1.5 px", |o, s| o.translate(px(s, 0., 1.5)), false),
];

fn main() -> Result<()> {
    let root = std::env::args().nth(1).map_or_else(Book::default_root, Into::into);
    let t = Instant::now();
    let pages = Book::open(&root)?.pages()?;
    let words: Vec<(Scale, &Word)> = pages
        .iter()
        .flat_map(|p| p.words.iter().map(move |w| (p.scale, w)))
        .collect();
    eprintln!("loaded {} words in {:.1?}", words.len(), t.elapsed());

    let t = Instant::now();
    let results: Vec<Vec<Report>> = words
        .par_iter()
        .map(|&(scale, w)| {
            let r = Reference::new(&w.outline, scale).expect("non-empty word");
            EDITS
                .iter()
                .map(|(_, edit, _)| r.judge(&edit(&w.outline, scale), &LIMITS))
                .collect()
        })
        .collect();
    eprintln!("judged {} edits in {:.1?}", words.len() * EDITS.len(), t.elapsed());

    println!("| Edit | Expected | Pass | Shift fail | Stroke fail | Curve fail | Topology fail | Max shift px |");
    println!("| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |");
    for (k, (name, _, expect)) in EDITS.iter().enumerate() {
        let col: Vec<&Report> = results.iter().map(|r| &r[k]).collect();
        let count = |f: Failure| col.iter().filter(|r| r.failures(&LIMITS).contains(&f)).count();
        println!(
            "| {name} | {} | {} | {} | {} | {} | {} | {:.3} |",
            if *expect { "pass" } else { "fail" },
            col.iter().filter(|r| r.passes(&LIMITS)).count(),
            count(Failure::Shift),
            count(Failure::Stroke),
            count(Failure::Straightened),
            count(Failure::Topology),
            col.iter().map(|r| r.shift_px).fold(0., f32::max),
        );
    }
    // Words that disagree with the expectation, for inspection.
    for (k, (name, _, expect)) in EDITS.iter().enumerate() {
        let wrong: Vec<_> = results
            .iter()
            .zip(&words)
            .filter(|(r, _)| r[k].passes(&LIMITS) != *expect)
            .take(5)
            .collect();
        for (r, (_, w)) in wrong {
            eprintln!(
                "{name}: page {} row {} slot {} {} → {:?} {:?}",
                w.page, w.row, w.slot, w.text, r[k].failures(&LIMITS), r[k]
            );
        }
    }
    Ok(())
}
