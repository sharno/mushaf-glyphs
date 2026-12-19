//! Prints the yardstick's view of one word, moved or as an archive draws
//! it, for diagnosis.
//!
//! usage: inspect PAGE ROW SLOT (DX_PX DY_PX | ARCHIVE) [PNG]
//! PNG gets original, candidate and their difference at 8×, with joins
//! stepping over 0.25 px and ripples over 0.25 px ringed.

use anyhow::{Context, Result};
use mushaf_glyphs::archive;
use mushaf_glyphs::draw;
use mushaf_glyphs::judge::{FAR, LIMITS, Limits, MAX_SHIFT, Reference};
use mushaf_glyphs::outline::Pt;
use mushaf_glyphs::source::Book;

/// What the word is judged as.
enum Candidate {
    Moved(Pt),
    Archive(String),
}

fn main() -> Result<()> {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let usage = "usage: inspect PAGE ROW SLOT (DX DY | ARCHIVE) [PNG]";
    let n = |i: usize| -> Result<f32> { Ok(a.get(i).context(usage)?.parse()?) };
    let number = n(0)? as u16;
    let page = Book::open(&Book::default_root())?.page(number)?;
    let (row, slot) = (n(1)? as u8, n(2)? as u8);
    let (candidate, png) = match (n(3), n(4)) {
        (Ok(dx), Ok(dy)) => (Candidate::Moved(Pt::new(dx, dy)), a.get(5)),
        _ => (Candidate::Archive(a.get(3).context(usage)?.clone()), a.get(4)),
    };
    let tokens = page.tokens();
    let at = tokens.iter().position(|t| t.place() == (row, slot)).context("no such token")?;
    let w = &tokens[at];
    let s = page.scale.0;
    let cand = match candidate {
        Candidate::Moved(d) => w.outline().translate(Pt::new(d.x / s, d.y / s)),
        Candidate::Archive(path) => {
            let arc = archive::unpack(&std::fs::read(path)?)?;
            let stored = arc.pages.get(number as usize - 1).context("no such page")?;
            arc.outline(stored.tokens.get(at).context("no such token")?, arc.scale(number, stored))
        }
    };
    let r = Reference::new(w.outline(), page.scale).context("empty")?;
    println!("scale {s} contours {} points {}", w.outline().0.len(), w.outline().points());
    println!("{:?}", r.judge(&cand, &LIMITS));
    for (a, b, res) in r.straight_spans(&cand, &LIMITS) {
        println!("straight {a:?} → {b:?} len {:.2} residual {res:.3}", (b - a).len());
    }
    for j in r.joins(&cand) {
        println!("{j:?}");
    }
    println!("{}", r.explain(&cand));
    if let Some(path) = png {
        const ZOOM: f32 = 8.;
        let frame = r.frame();
        let (cw, h) = draw::cell(frame, ZOOM);
        let mut pix = tiny_skia::Pixmap::new(cw, 3 * h).context("sheet size")?;
        pix.fill(tiny_skia::Color::from_rgba8(draw::PAPER[0], draw::PAPER[1], draw::PAPER[2], 255));
        draw::ink(&mut pix, w.outline(), frame, ZOOM, 0., 0.);
        draw::ink(&mut pix, &cand, frame, ZOOM, 0., h as f32);
        draw::difference(&mut pix, w.outline(), &cand, frame, ZOOM, 0, 2 * h);
        // Every other check out of reach, so only joins and ripples ring.
        let strict = Limits { shift_px: MAX_SHIFT, stroke_rel: 10., stroke_abs_px: FAR, bend_px: FAR, join_px: Some(0.25), wobble_px: Some(0.25), ..LIMITS };
        let rings: Vec<(Pt, f32)> = r.judge_spots(&cand, &strict).1.iter().map(|s| (s.at, s.radius)).collect();
        (0..3).for_each(|k| draw::rings(&mut pix, &rings, frame, ZOOM, 0., (k * h) as f32));
        pix.save_png(path)?;
    }
    Ok(())
}
