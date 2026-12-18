//! Prints the yardstick's view of one word under a move, for diagnosis.
//!
//! usage: inspect PAGE ROW SLOT DX_PX DY_PX

use anyhow::{Context, Result};
use mushaf_parts::judge::{LIMITS, Reference};
use mushaf_parts::outline::Pt;
use mushaf_parts::source::Book;

fn main() -> Result<()> {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let n = |i: usize| -> Result<f32> { Ok(a.get(i).context("usage: inspect PAGE ROW SLOT DX DY")?.parse()?) };
    let page = Book::open(&Book::default_root())?.page(n(0)? as u16)?;
    let (row, slot) = (n(1)? as u8, n(2)? as u8);
    let w = page.tokens().into_iter().find(|t| t.place() == (row, slot)).context("no such token")?;
    let s = page.scale.0;
    let cand = w.outline().translate(Pt::new(n(3)? / s, n(4)? / s));
    let r = Reference::new(w.outline(), page.scale).context("empty")?;
    println!("scale {s} contours {} points {}", w.outline().0.len(), w.outline().points());
    println!("{:?}", r.judge(&cand, &LIMITS));
    for (a, b, res) in r.straight_spans(&cand, &LIMITS) {
        println!("straight {a:?} → {b:?} len {:.2} residual {res:.3}", (b - a).len());
    }
    println!("{}", r.explain(&cand));
    Ok(())
}
