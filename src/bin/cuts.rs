//! Checks the letter cutter: how often it cuts, and that the cut pieces
//! together still draw the original word (judged at strict limits).
//!
//! usage: cuts stats STRIDE | cuts sheet OUT.png PAGE:ROW:SLOT ...

use anyhow::{Context, Result, bail};
use mushaf_glyphs::cut::{SETTINGS, letters};
use mushaf_glyphs::draw::{self, PAPER};
use mushaf_glyphs::judge::{LIMITS, Reference};
use mushaf_glyphs::outline::{Outline, Pt};
use mushaf_glyphs::piece;
use mushaf_glyphs::raster::SS;
use mushaf_glyphs::source::Book;
use rayon::prelude::*;
use tiny_skia::{Color, FillRule, Paint, Pixmap, Transform};

const COLORS: [[u8; 3]; 4] = [[25, 45, 41], [200, 90, 30], [40, 110, 200], [150, 40, 150]];

fn stats(stride: usize) -> Result<()> {
    let book = Book::open(&Book::default_root())?;
    let pages: Vec<_> = (1..=604u16).step_by(stride).collect::<Vec<_>>().into_par_iter().map(|n| book.page(n)).collect::<Result<_>>()?;
    let rows: Vec<(usize, usize, usize, bool)> = pages
        .par_iter()
        .flat_map_iter(|p| p.words.iter().map(move |w| (p.scale, w)))
        .map(|(scale, w)| {
            let cut = letters(&w.outline, scale.0, &SETTINGS);
            let r = Reference::new(&w.outline, scale).expect("non-empty");
            let report = r.judge(&cut, &LIMITS);
            if !report.passes(&LIMITS) {
                eprintln!("p{} r{} s{}: {:?}", w.page, w.row, w.slot, report);
            }
            (piece::pieces(&w.outline).len(), piece::pieces(&cut).len(), cut.points(), report.passes(&LIMITS))
        })
        .collect();
    let sum = |f: fn(&(usize, usize, usize, bool)) -> usize| rows.iter().map(f).sum::<usize>();
    println!(
        "every {stride}th page: {} words, pieces {} → {}, cut outline points {}, {} still draw the original",
        rows.len(),
        sum(|r| r.0),
        sum(|r| r.1),
        sum(|r| r.2),
        rows.iter().filter(|r| r.3).count()
    );
    Ok(())
}

fn sheet(out: &str, ids: &[String]) -> Result<()> {
    const ZOOM: f32 = 6.;
    const GAP: u32 = 20;
    let book = Book::open(&Book::default_root())?;
    let words: Vec<(f32, Outline, Outline, mushaf_glyphs::raster::Frame)> = ids
        .iter()
        .map(|id| {
            let [page, row, slot]: [u16; 3] = id.split(':').map(str::parse).collect::<Result<Vec<u16>, _>>()?.try_into().ok().context("PAGE:ROW:SLOT")?;
            let p = book.page(page)?;
            let w = p.words.iter().find(|w| (w.row as u16, w.slot as u16) == (row, slot)).context("no such word")?;
            let frame = *Reference::new(&w.outline, p.scale).context("empty")?.frame();
            Ok((p.scale.0, w.outline.clone(), letters(&w.outline, p.scale.0, &SETTINGS), frame))
        })
        .collect::<Result<_>>()?;
    let cells: Vec<(u32, u32)> = words.iter().map(|w| draw::cell(&w.3, ZOOM)).collect();
    let width = cells.iter().map(|c| 2 * c.0 + 3 * GAP).max().unwrap_or(0);
    let height = cells.iter().map(|c| c.1 + GAP).sum::<u32>() + GAP;
    let mut pix = Pixmap::new(width, height).context("sheet size")?;
    pix.fill(Color::from_rgba8(PAPER[0], PAPER[1], PAPER[2], 255));
    cells.iter().zip(&words).fold(GAP, |y, ((cw, ch), (_, orig, cut, frame))| {
        draw::ink(&mut pix, orig, frame, ZOOM, GAP as f32, y as f32);
        let h = frame.h as f32 / SS;
        let place = |p: Pt| {
            let q = frame.px(p);
            Pt::new((2 * GAP + cw) as f32 + q.x * ZOOM, y as f32 + (h - q.y) * ZOOM)
        };
        // Pieces in turn, by left edge, so neighbours differ.
        let mut ps: Vec<Outline> = piece::pieces(cut).iter().map(|p| p.outline(cut)).collect();
        ps.sort_by(|a, b| a.bounds().map_or(0., |b| b.min.x).total_cmp(&b.bounds().map_or(0., |b| b.min.x)));
        ps.iter().enumerate().for_each(|(i, o)| {
            let mut paint = Paint::default();
            let c = COLORS[i % COLORS.len()];
            paint.set_color(Color::from_rgba8(c[0], c[1], c[2], 200));
            if let Some(path) = o.path(place) {
                pix.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
            }
        });
        y + ch + GAP
    });
    pix.save_png(out)?;
    Ok(())
}

fn main() -> Result<()> {
    let a: Vec<String> = std::env::args().skip(1).collect();
    match a.as_slice() {
        [cmd, stride] if cmd == "stats" => stats(stride.parse()?),
        [cmd, out, ids @ ..] if cmd == "sheet" => sheet(out, ids),
        _ => bail!("usage: cuts stats STRIDE | cuts sheet OUT.png PAGE:ROW:SLOT ..."),
    }
}
