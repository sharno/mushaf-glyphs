// Use Hifz's row raster size and bleed so the comparison includes marks
// above and below the nominal line box. Work at the same f32 precision.
use super::{Page, Piece, Row};
use anyhow::{Context, Result, ensure};
use tiny_skia::{FillRule, Paint, Path, PathBuilder, Pixmap, PixmapPaint, Rect, Transform};
const BLEED: f32 = 40.;
const MEASURE: f32 = 1120.;
const WIDTH: u32 = 1200;
const PINE: u32 = 0x10594d;
const GOLD: u32 = 0xae813b;
const PAPER: u32 = 0xfaf8f1;
const INK: u32 = 0x192d29;
fn width(row: &Row) -> f32 {
    match row {
        Row::Text(ts) => ts.iter().map(|t| f32::from(t.advance)).sum(),
        Row::Heading(_) | Row::Basmala => 0.,
    }
}
fn fill(pix: &mut Pixmap, path: &Path, ink: u32, transform: Transform) {
    let [_, r, g, b] = ink.to_be_bytes();
    let mut paint = Paint::default();
    paint.set_color_rgba8(r, g, b, 255);
    pix.fill_path(
        path,
        &paint,
        FillRule::Winding,
        transform.post_translate(0., BLEED),
        None,
    );
}
fn center(pix: &mut Pixmap, path: &Path, y: f32, height: f32) {
    let b = path.bounds();
    let s = (height / b.height()).min(900. / b.width());
    fill(
        pix,
        path,
        PINE,
        Transform::from_row(
            s,
            0.,
            0.,
            -s,
            600. - (b.left() + b.right()) * 0.5 * s,
            y + (b.top() + b.bottom()) * 0.5 * s,
        ),
    );
}
fn heading(pix: &mut Pixmap, y: f32) {
    let r = y * 0.84;
    let mut pill = PathBuilder::new();
    if let Some(rect) = Rect::from_ltrb(12. + r, y - r, 1188. - r, y + r) {
        pill.push_rect(rect);
    }
    pill.push_circle(12. + r, y, r);
    pill.push_circle(1188. - r, y, r);
    if let Some(path) = pill.finish() {
        fill(pix, &path, 0xe1ece4, Transform::identity());
    }
    for x in [158., 1042.] {
        for (k, color) in [(0.31, GOLD), (0.22, PINE), (0.09, PAPER)] {
            if let Some(circle) = PathBuilder::from_circle(x, y, y * k) {
                fill(pix, &circle, color, Transform::identity());
            }
        }
    }
}
pub fn rows(page: &Page, n: u16) -> Result<Vec<Pixmap>> {
    let step = if n <= 2 { 178u32 } else { 124 };
    let em = f32::from(page.layout.em);
    let scale = (MEASURE / page.layout.rows.iter().map(width).fold(0., f32::max))
        .min(step as f32 * 0.76 / em);
    let y = step as f32 / 2.;
    let mut paths = page.paths.iter();
    let result = page
        .layout
        .rows
        .iter()
        .map(|row| -> Result<Pixmap> {
            let mut pix = Pixmap::new(WIDTH, step + 80).context("row size")?;
            let mut next = || paths.next().context("missing outline");
            match row {
                Row::Heading(_) => {
                    heading(&mut pix, y);
                    center(&mut pix, next()?, y, 1.38 * y);
                }
                Row::Basmala => center(&mut pix, next()?, y, 1.6 * y),
                Row::Text(items) => {
                    let length = width(row) * scale;
                    let gaps = items.len().saturating_sub(1) as f32;
                    let space = if n > 2 && length > MEASURE * 0.82 && gaps > 0. {
                        (MEASURE - length) / gaps
                    } else {
                        0.
                    };
                    let mut right = 600. + (length + space * gaps) / 2.;
                    for item in items {
                        let left = right - f32::from(item.advance) * scale;
                        let color = match item.piece {
                            Piece::Word(..) => INK,
                            Piece::Marker => GOLD,
                        };
                        fill(
                            &mut pix,
                            next()?,
                            color,
                            Transform::from_row(scale, 0., 0., -scale, left, y + em * scale * 0.34),
                        );
                        right = left - space;
                    }
                }
            }
            Ok(pix)
        })
        .collect::<Result<_>>()?;
    ensure!(paths.next().is_none(), "extra outlines");
    Ok(result)
}

pub fn sheet(lines: &[Pixmap]) -> Result<Pixmap> {
    let step = lines
        .first()
        .context("no lines")?
        .height()
        .checked_sub(80)
        .context("missing row margins")?;
    let height = step
        .checked_mul(u32::try_from(lines.len())?)
        .and_then(|n| n.checked_add(80))
        .context("page height")?;
    let mut canvas = Pixmap::new(WIDTH, height).context("page size")?;
    let [_, r, g, b] = PAPER.to_be_bytes();
    canvas.fill(tiny_skia::Color::from_rgba8(r, g, b, 255));
    for (i, line) in lines.iter().enumerate() {
        canvas.draw_pixmap(
            0,
            i32::try_from(i * step as usize)?,
            line.as_ref(),
            &PixmapPaint::default(),
            Transform::identity(),
            None,
        );
    }
    Ok(canvas)
}
