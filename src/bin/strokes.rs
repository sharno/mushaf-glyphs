//! Trial of the stroke model: every word rebuilt from centre lines and
//! radius profiles, judged against its original under the loose limits, and
//! its size estimated next to the outline refit of the same words.
//!
//! usage: strokes STRIDE [centre= radius= spur= grid= rgrid=]
//!        strokes sheet OUT.png PAGE:ROW:SLOT ...

use anyhow::{Context, Result};
use mushaf_glyphs::draw::{self, Label, PAPER};
use mushaf_glyphs::fit::{PARAMS, Params, encode};
use mushaf_glyphs::grid::GridPt;
use mushaf_glyphs::judge::{Failure, LOOSE, Reference, Report};
use mushaf_glyphs::outline::{Kind, Outline, Pt};
use mushaf_glyphs::source::{Book, Word};
use mushaf_glyphs::stroke::{self, Stroke, TOL, Tolerances};
use rayon::prelude::*;
use std::collections::HashMap;

/// The outline fitter's best loose settings (refit 40 limits=loose …).
const OUTLINE: Params = Params { width_share: 0.15, min_tol: 0.4, max_tol: 0.9, ..PARAMS };

struct Trial {
    strokes: Vec<Stroke>,
    /// Branches whose chains missed their tolerance.
    unfit: usize,
    outline: Outline,
    report: Report,
}

fn trial(w: &Word, r: &Reference, t: &Tolerances) -> Trial {
    let f = r.frame();
    let shapes = stroke::shapes(&w.outline, f);
    let fitted: Vec<Result<Stroke, stroke::Unfit>> =
        shapes.iter().flat_map(|shape| stroke::skeleton(shape, t)).map(|b| stroke::fit(&b, t)).collect();
    let unfit = fitted.iter().filter(|s| s.is_err()).count();
    let strokes: Vec<Stroke> = fitted.into_iter().flatten().collect();
    let outline = stroke::rebuild(&strokes, f);
    let report = r.judge(&outline, &LOOSE);
    Trial { strokes, unfit, outline, report }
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

/// Successive differences of a run of grid points, starting from the origin.
fn deltas(pts: impl Iterator<Item = GridPt>) -> Vec<(i32, i32)> {
    pts.scan(GridPt::default(), |prev, p| {
        let d = p - *prev;
        *prev = p;
        Some((d.x, d.y))
    })
    .collect()
}

/// Bits a plain order-0 coder needs for the strokes: knot positions as
/// deltas on the centre grid, radii as deltas on the radius grid, knot
/// counts per stroke and stroke counts per word.
fn stroke_bits(ws: &[&[Stroke]]) -> f64 {
    let knots = || ws.iter().flat_map(|ss| ss.iter()).flat_map(Stroke::knots);
    let at: Vec<(i32, i32)> = deltas(knots().map(|k| GridPt::snap(k.at, TOL.grid)));
    let r: Vec<i32> = knots()
        .scan(0, |prev, k| {
            let v = (k.r / TOL.radius_grid).round() as i32;
            let d = v - *prev;
            *prev = v;
            Some(d)
        })
        .collect();
    let counts = ws.iter().flat_map(|ss| ss.iter()).map(|s| s.knots().count());
    let per_word = ws.iter().map(|ss| ss.len());
    let parts = [bits(at.iter().map(|d| d.0)) + bits(at.iter().map(|d| d.1)), bits(r.into_iter()), bits(counts), bits(per_word)];
    eprintln!("  bits: positions {:.0}, radii {:.0}, knot counts {:.0}, stroke counts {:.0}", parts[0], parts[1], parts[2], parts[3]);
    parts.iter().sum()
}

fn parse(a: &[String]) -> Result<Tolerances> {
    a.iter().try_fold(TOL, |t, kv| {
        let (k, v) = kv.split_once('=').context("key=value")?;
        let v: f32 = v.parse()?;
        Ok(match k {
            "centre" => Tolerances { centre: v, ..t },
            "radius" => Tolerances { radius: v, ..t },
            "spur" => Tolerances { spur: v, ..t },
            "grid" => Tolerances { grid: v, ..t },
            "rgrid" => Tolerances { radius_grid: v, ..t },
            _ => anyhow::bail!("unknown key {k}"),
        })
    })
}

fn stats(stride: usize, t: &Tolerances) -> Result<()> {
    eprintln!("{t:?}");
    let book = Book::open(&Book::default_root())?;
    let pages: Vec<_> = (1..=604u16).step_by(stride).collect::<Vec<_>>().into_par_iter().map(|n| book.page(n)).collect::<Result<_>>()?;
    let words: Vec<_> = pages.iter().flat_map(|p| p.words.iter().map(move |w| (p.scale, w))).collect();
    let out: Vec<(Trial, mushaf_glyphs::fit::Encoded)> = words
        .par_iter()
        .map(|&(scale, w)| {
            let r = Reference::new(&w.outline, scale).context("empty word")?;
            Ok((trial(w, &r, t), encode(&w.outline, &r, &LOOSE, &OUTLINE)))
        })
        .collect::<Result<_>>()?;
    let n = out.len();
    let pass = out.iter().filter(|o| o.0.report.passes(&LOOSE)).count();
    let kinds = [Failure::Shift, Failure::Stroke, Failure::Straightened, Failure::Topology]
        .map(|k| format!("{k:?} {}", out.iter().filter(|o| o.0.report.failures(&LOOSE).contains(&k)).count()));
    let strokes: usize = out.iter().map(|o| o.0.strokes.len()).sum();
    let unfit: usize = out.iter().map(|o| o.0.unfit).sum();
    let knots: usize = out.iter().flat_map(|o| &o.0.strokes).map(|s| s.knots().count()).sum();
    let lengths: Vec<f32> = out.iter().flat_map(|o| &o.0.strokes).map(|s| s.knots().zip(s.knots().skip(1)).map(|(a, b)| (b.at - a.at).len()).sum()).collect();
    let short = |l: f32| lengths.iter().filter(|&&x| x < l).count();
    eprintln!("  strokes shorter than 1 px {}, 2 px {}, 4 px {}; strokes with no controls {}", short(1.), short(2.), short(4.),
        out.iter().flat_map(|o| &o.0.strokes).filter(|s| s.controls.is_empty()).count());
    let sb = stroke_bits(&out.iter().map(|o| o.0.strokes.as_slice()).collect::<Vec<_>>());
    let od: Vec<(i32, i32, Kind)> = out
        .iter()
        .flat_map(|o| {
            o.1.fit.contours.iter().flatten().scan(GridPt::default(), |prev, s| {
                let d = s.at - *prev;
                *prev = s.at;
                Some((d.x, d.y, s.kind))
            }).collect::<Vec<_>>()
        })
        .collect();
    let ob = bits(od.iter().map(|d| d.0)) + bits(od.iter().map(|d| d.1)) + bits(od.iter().map(|d| d.2));
    let book_mb = |b: f64| b / 8. * 77433. / n as f64 / 1e6;
    // Per word, the cheaper model at each model's average bits per stored
    // value, counting only words whose strokes pass.
    let (per_knot, per_point) = (sb / knots as f64, ob / od.len() as f64);
    let (best, strokes_won) = out.iter().fold((0f64, 0usize), |(sum, won), o| {
        let outline = o.1.fit.points() as f64 * per_point;
        let strokes = o.0.strokes.iter().map(|s| s.knots().count()).sum::<usize>() as f64 * per_knot;
        if o.0.report.passes(&LOOSE) && o.0.unfit == 0 && strokes < outline { (sum + strokes, won + 1) } else { (sum + outline, won) }
    });
    println!("  per word cheaper of the two: strokes win {strokes_won} words; ≈ {:.2} MB ({per_knot:.1} bits per knot, {per_point:.1} per point)", book_mb(best));
    println!("every {stride}th page: {n} words");
    println!("  strokes: {pass} pass ({:.1}%); failing: {}", 100. * pass as f64 / n as f64, kinds.join(", "));
    println!("  {strokes} strokes, {unfit} branches unfit; {knots} knots");
    println!("  stroke bits {sb:.0} ≈ {:.2} MB for the book", book_mb(sb));
    println!("  outline refit: {} points, all pass: {}; bits {ob:.0} ≈ {:.2} MB", od.len(), out.iter().all(|o| o.1.report.passes(&LOOSE)), book_mb(ob));
    Ok(())
}

fn sheet(out: &str, ids: &[String]) -> Result<()> {
    let book = Book::open(&Book::default_root())?;
    let font = std::fs::read("/System/Library/Fonts/Supplemental/Arial.ttf")?;
    let label = Label::new(&font).context("label font")?;
    let zoom = 8.;
    let gap = 24u32;
    let rows: Vec<_> = ids
        .iter()
        .map(|id| -> Result<_> {
            let [p, row, slot] = id.split(':').map(str::parse::<u16>).collect::<Result<Vec<_>, _>>()?[..] else {
                anyhow::bail!("word id {id} is not PAGE:ROW:SLOT")
            };
            let page = book.page(p)?;
            let w = page.words.iter().find(|w| (w.row as u16, w.slot as u16) == (row, slot)).context("no such word")?.clone();
            let r = Reference::new(&w.outline, page.scale).context("empty word")?;
            let t = trial(&w, &r, &TOL);
            Ok((id.clone(), w, *r.frame(), t))
        })
        .collect::<Result<_>>()?;
    let cells: Vec<(u32, u32)> = rows.iter().map(|r| draw::cell(&r.2, zoom)).collect();
    let width = cells.iter().map(|c| 3 * c.0 + 4 * gap).max().unwrap_or(0).max(1200);
    let height: u32 = cells.iter().map(|c| c.1 + 34 + gap).sum::<u32>() + gap;
    let mut pix = tiny_skia::Pixmap::new(width, height).context("sheet size")?;
    pix.fill(tiny_skia::Color::from_rgba8(PAPER[0], PAPER[1], PAPER[2], 255));
    let mut y = gap;
    for ((id, w, frame, t), (cw, ch)) in rows.iter().zip(&cells) {
        let font_pt = |p: Pt| (p + frame.origin) * (1. / frame.scale);
        let stored: Vec<(Pt, Kind)> = t
            .strokes
            .iter()
            .flat_map(|s| {
                std::iter::once((s.start.at, Kind::On)).chain(s.controls.iter().map(|k| (k.at, Kind::Quad))).chain(std::iter::once((s.end.at, Kind::On)))
            })
            .map(|(p, k)| (font_pt(p), k))
            .collect();
        let text = format!(
            "{id}  {} strokes, {} knots (original {} points)  shift {:.2} px, stroke run {} ({:.2} px), straightened {}, {:?}",
            t.strokes.len(),
            t.strokes.iter().map(|s| s.knots().count()).sum::<usize>(),
            w.outline.points(),
            t.report.shift_px,
            t.report.stroke.run,
            t.report.stroke.change_px,
            t.report.straightened,
            t.report.topology
        );
        label.draw(&mut pix, gap as f32, (y + 26) as f32, 18., &text);
        let y0 = y + 34;
        let col = |k: u32| gap + k * (cw + gap);
        draw::ink(&mut pix, &w.outline, frame, zoom, col(0) as f32, y0 as f32);
        draw::difference(&mut pix, &w.outline, &t.outline, frame, zoom, col(1), y0);
        draw::points(&mut pix, &t.outline, &stored, frame, zoom, col(2) as f32, y0 as f32);
        y += ch + 34 + gap;
    }
    pix.save_png(out)?;
    println!("{out}");
    Ok(())
}

fn main() -> Result<()> {
    let a: Vec<String> = std::env::args().skip(1).collect();
    match a.as_slice() {
        [cmd, out, ids @ ..] if cmd == "sheet" => sheet(out, ids),
        [stride, keys @ ..] => stats(stride.parse()?, &parse(keys)?),
        _ => anyhow::bail!("usage: strokes STRIDE | strokes sheet OUT.png PAGE:ROW:SLOT ..."),
    }
}
