//! Review sheets for the fixed 40 words, read back from an archive:
//! original, decoded, difference, stored points.
//!
//! usage: sheet ARCHIVE OUT_DIR [PAGE:ROW:SLOT ...]
//! With word ids, renders only those, at 10× instead of 4×.

use anyhow::{Context, Result};
use mushaf_glyphs::draw::{self, Label, PAPER};
use mushaf_glyphs::archive::{self, BASE};
use mushaf_glyphs::judge::{LIMITS, Reference};
use mushaf_glyphs::outline::{Kind, Pt};
use mushaf_glyphs::review::{Id, select};
use mushaf_glyphs::source::Book;
use rayon::prelude::*;
use std::{fs, path::PathBuf};

const PER_SHEET: usize = 10;
const GAP: u32 = 24;
const LABEL: u32 = 34;

fn main() -> Result<()> {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let [path, out, ids @ ..] = a.as_slice() else { anyhow::bail!("usage: sheet ARCHIVE OUT_DIR [PAGE:ROW:SLOT ...]") };
    let out = PathBuf::from(out);
    let arc = archive::unpack(&fs::read(path)?)?;
    let pages = Book::open(&Book::default_root())?.pages()?;
    let only: Vec<Id> = ids
        .iter()
        .map(|s| match s.split(':').collect::<Vec<_>>()[..] {
            [page, row, slot] => Ok(Id { page: page.parse()?, row: row.parse()?, slot: slot.parse()? }),
            _ => anyhow::bail!("word id {s} is not PAGE:ROW:SLOT"),
        })
        .collect::<Result<_>>()?;
    let zoom = if only.is_empty() { 4. } else { 10. };
    let picks: Vec<(Id, &str)> = if only.is_empty() {
        select(&pages)
    } else {
        only.iter().map(|&id| (id, "chosen")).collect()
    };
    fs::create_dir_all(&out)?;
    let list: String = picks
        .iter()
        .map(|(id, why)| format!("{} {} {} {why}\n", id.page, id.row, id.slot))
        .collect();
    if ids.is_empty() {
        fs::write(out.join("review.txt"), list)?;
    }
    let font = fs::read("/System/Library/Fonts/Supplemental/Arial.ttf")?;
    let label = Label::new(&font).context("label font")?;

    let rows: Vec<_> = picks
        .par_iter()
        .map(|(id, why)| {
            let page = &pages[id.page as usize - 1];
            let w = page.words.iter().find(|w| Id::of(w) == *id).expect("picked word exists");
            let r = Reference::new(&w.outline, page.scale).expect("non-empty");
            let stored = &arc.pages[id.page as usize - 1];
            let at = page.tokens().iter().position(|t| t.place() == (id.row, id.slot)).expect("token of the word");
            let t = &stored.tokens[at];
            let u = t.shape.grid().units(BASE, page.scale.0);
            let points: Vec<(Pt, Kind)> = arc.contours(t).iter().flatten().map(|s| (s.at.font(u), s.kind)).collect();
            let decoded = arc.outline(t, page.scale);
            let report = r.judge(&decoded, &LIMITS);
            (*id, *why, w, *r.frame(), (t.shape.grid(), t.shape.uses().len(), decoded, points, report))
        })
        .collect();

    for (n, chunk) in rows.chunks(PER_SHEET).enumerate() {
        let cells: Vec<(u32, u32)> = chunk.iter().map(|r| draw::cell(&r.3, zoom)).collect();
        let width = cells.iter().map(|c| 4 * c.0 + 5 * GAP).max().unwrap_or(0).max(900);
        let height: u32 = cells.iter().map(|c| c.1 + LABEL + GAP).sum::<u32>() + GAP;
        let mut pix = tiny_skia::Pixmap::new(width, height).context("sheet size")?;
        pix.fill(tiny_skia::Color::from_rgba8(PAPER[0], PAPER[1], PAPER[2], 255));
        let mut y = GAP;
        for ((id, why, w, frame, enc), (cw, ch)) in chunk.iter().zip(&cells) {
            let original = w.outline.points();
            let (grid, uses, decoded, points, report) = enc;
            let text = format!(
                "p{} r{} s{}  {why}  points {original} → {} ({:.0}%)  {grid:?} grid  {uses} shared  shift {:.2} px",
                id.page, id.row, id.slot, points.len(), 100. * points.len() as f64 / original as f64, report.shift_px
            );
            label.draw(&mut pix, GAP as f32, (y + 26) as f32, 24., &text);
            let y0 = y + LABEL;
            let col = |k: u32| (GAP + k * (cw + GAP)) as f32;
            draw::ink(&mut pix, &w.outline, frame, zoom, col(0), y0 as f32);
            draw::ink(&mut pix, decoded, frame, zoom, col(1), y0 as f32);
            draw::difference(&mut pix, &w.outline, decoded, frame, zoom, col(2) as u32, y0);
            draw::points(&mut pix, decoded, points, frame, zoom, col(3), y0 as f32);
            y += ch + LABEL + GAP;
        }
        let name = if only.is_empty() { format!("sheet-{}.png", n + 1) } else { format!("words-{}.png", n + 1) };
        pix.save_png(out.join(name))?;
    }
    eprintln!("wrote {} sheets to {out:?}", rows.len().div_ceil(PER_SHEET));
    Ok(())
}
