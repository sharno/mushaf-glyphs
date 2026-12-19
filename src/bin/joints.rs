//! Distribution of turn angles at on-curve joints of the original outlines,
//! to see whether calligraphic corners separate from smooth joins.
use anyhow::Result;
use mushaf_glyphs::outline::{Pt, Seg};
use mushaf_glyphs::source::Book;

fn main() -> Result<()> {
    let pages = Book::open(&Book::default_root())?.pages()?;
    let mut hist = [0usize; 18];
    let mut lines = 0usize;
    let mut quads = 0usize;
    for pg in &pages {
        for w in &pg.words {
            for c in &w.outline.0 {
                let segs: Vec<(Pt, Seg)> = c.pieces().collect();
                for (i, &(a, s)) in segs.iter().enumerate() {
                    let out_dir = match s {
                        Seg::Line(p) => { lines += 1; p - a }
                        Seg::Quad(k, _) => { quads += 1; k - a }
                    };
                    let (pa, ps) = segs[(i + segs.len() - 1) % segs.len()];
                    let in_dir = match ps { Seg::Line(p) => p - pa, Seg::Quad(k, p) => p - k };
                    if let (Some(u), Some(v)) = (in_dir.unit(), out_dir.unit()) {
                        let ang = u.cross(v).atan2(u.dot(v)).abs().to_degrees();
                        hist[((ang / 10.) as usize).min(17)] += 1;
                    }
                }
            }
        }
    }
    let total: usize = hist.iter().sum();
    println!("segments: {lines} lines, {quads} quads");
    for (k, n) in hist.iter().enumerate() {
        println!("{:>3}–{:<3}° {:>9} {:5.2}%", k * 10, k * 10 + 10, n, 100. * *n as f64 / total as f64);
    }
    Ok(())
}
