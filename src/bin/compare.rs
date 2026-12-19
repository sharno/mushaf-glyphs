//! Whole pages as Hifz draws them (1,200 px rows), from the original fonts
//! and from an archive, side by side with their difference: shared ink
//! dark, original only red, archive only blue.
//!
//! usage: compare ARCHIVE OUT_DIR [ZOOM] PAGE ...

use anyhow::{Context, Result};
use mushaf_glyphs::archive;
use mushaf_glyphs::draw::PAPER;
use mushaf_glyphs::outline::{Outline, Pt};
use mushaf_glyphs::source::{Book, Scale};
use std::path::Path;
use tiny_skia::{Color, FillRule, Paint, PathBuilder, Pixmap, Transform};

const WIDTH: f32 = 1200.;
const RIGHT: f32 = 1160.;
const INK: [u8; 3] = [25, 45, 41];
const ONLY_ORIGINAL: [u8; 3] = [214, 40, 40];
const ONLY_ARCHIVE: [u8; 3] = [30, 100, 230];

/// Every text row's tokens placed right to left from `RIGHT`, in image px.
fn layout(rows: &[Vec<(f32, Outline)>], Scale(scale): Scale, step: f32, zoom: f32) -> Option<tiny_skia::Path> {
    let mut b = PathBuilder::new();
    rows.iter().enumerate().for_each(|(r, row)| {
        let baseline = (r as f32 + 0.75) * step;
        row.iter().fold(0f32, |pen, (advance, o)| {
            let x0 = RIGHT - (pen + advance) * scale;
            if let Some(p) = o.path(|q: Pt| Pt::new((x0 + q.x * scale) * zoom, (baseline - q.y * scale) * zoom)) {
                b.push_path(&p);
            }
            pen + advance
        });
    });
    b.finish()
}

fn alpha(path: &Option<tiny_skia::Path>, w: u32, h: u32) -> Result<Pixmap> {
    let mut pix = Pixmap::new(w, h).context("page size")?;
    if let Some(p) = path {
        let mut paint = Paint::default();
        paint.set_color(Color::BLACK);
        pix.fill_path(p, &paint, FillRule::Winding, Transform::identity(), None);
    }
    Ok(pix)
}

fn page(arc: &archive::Archive, book: &Book, number: u16, zoom: f32, out: &Path) -> Result<()> {
    let orig = book.page(number)?;
    let stored = arc.pages.get(number as usize - 1).context("no such page")?;
    let scale = arc.scale(number, stored);
    let tokens = orig.tokens();
    let rows = |f: &dyn Fn(usize) -> (f32, Outline)| -> Vec<Vec<(f32, Outline)>> {
        orig.rows
            .iter()
            .scan(0usize, |at, &n| {
                let row = (*at..*at + n as usize).map(f).collect();
                *at += n as usize;
                Some(row)
            })
            .collect()
    };
    let a = rows(&|i| (tokens[i].advance(), tokens[i].outline().clone()));
    let b = rows(&|i| (stored.tokens[i].advance as f32, arc.outline(&stored.tokens[i], scale)));
    let step = if number <= 2 { 178. } else { 124. };
    let (w, h) = ((WIDTH * zoom) as u32, (orig.rows.len() as f32 * step * zoom) as u32 + 1);
    let (pa, pb) = (alpha(&layout(&a, orig.scale, step, zoom), w, h)?, alpha(&layout(&b, scale, step, zoom), w, h)?);
    let mut sheet = Pixmap::new(3 * w, h).context("sheet size")?;
    sheet.fill(Color::from_rgba8(PAPER[0], PAPER[1], PAPER[2], 255));
    let width = sheet.width() as usize;
    let data = sheet.data_mut();
    (0..h as usize).for_each(|y| {
        (0..w as usize).for_each(|x| {
            let i = y * w as usize + x;
            let (u, v) = (f32::from(pa.pixels()[i].alpha()) / 255., f32::from(pb.pixels()[i].alpha()) / 255.);
            let both = u.min(v);
            let mix = |k: usize, layers: &[(f32, [u8; 3])]| {
                let ink: f32 = layers.iter().map(|l| l.0).sum();
                (f32::from(PAPER[k]) * (1. - ink) + layers.iter().map(|l| l.0 * f32::from(l.1[k])).sum::<f32>()).round().clamp(0., 255.) as u8
            };
            let cells: [&[(f32, [u8; 3])]; 3] = [&[(u, INK)], &[(v, INK)], &[(both, INK), (u - both, ONLY_ORIGINAL), (v - both, ONLY_ARCHIVE)]];
            cells.iter().enumerate().for_each(|(c, layers)| {
                let j = (y * width + c * w as usize + x) * 4;
                (0..3).for_each(|k| data[j + k] = mix(k, layers));
                data[j + 3] = 255;
            });
        })
    });
    sheet.save_png(out.join(format!("page-{number}.png")))?;
    Ok(())
}

fn main() -> Result<()> {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let [path, out, rest @ ..] = a.as_slice() else { anyhow::bail!("usage: compare ARCHIVE OUT_DIR [ZOOM] PAGE ...") };
    let (zoom, pages) = match rest.split_first() {
        Some((z, ps)) if z.contains('.') => (z.parse()?, ps),
        _ => (1., rest),
    };
    let arc = archive::unpack(&std::fs::read(path)?)?;
    let book = Book::open(&Book::default_root())?;
    std::fs::create_dir_all(out)?;
    pages.iter().try_for_each(|p| page(&arc, &book, p.parse()?, zoom, Path::new(out)))
}
