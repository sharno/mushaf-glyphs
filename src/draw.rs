//! Review images: one row per word with the original, the candidate, their
//! difference and the candidate's stored points, all at the same zoom.

use crate::outline::{Kind, Outline, Pt};
use crate::raster::{Frame, SS};
use tiny_skia::{Color, FillRule, Paint, PathBuilder, Pixmap, Transform};

pub const PAPER: [u8; 3] = [250, 248, 241];
const INK: [u8; 3] = [25, 45, 41];
const ONLY_ORIGINAL: [u8; 3] = [214, 40, 40];
const ONLY_CANDIDATE: [u8; 3] = [30, 100, 230];


pub struct Label<'a> {
    face: ttf_parser::Face<'a>,
}
impl<'a> Label<'a> {
    pub fn new(data: &'a [u8]) -> Option<Self> {
        Some(Self { face: ttf_parser::Face::parse(data, 0).ok()? })
    }
    pub fn draw(&self, pix: &mut Pixmap, x: f32, baseline: f32, size: f32, text: &str) {
        let k = size / f32::from(self.face.units_per_em());
        let mut pen = x;
        let mut b = PathBuilder::new();
        for ch in text.chars() {
            let Some(id) = self.face.glyph_index(ch) else { continue };
            let mut c = crate::outline::Collector::new();
            self.face.outline_glyph(id, &mut c);
            let glyph = Outline(c.contours);
            if let Some(p) = glyph.path(|p| Pt::new(pen + p.x * k, baseline - p.y * k)) {
                b.push_path(&p);
            }
            pen += f32::from(self.face.glyph_hor_advance(id).unwrap_or(0)) * k;
        }
        if let Some(path) = b.finish() {
            pix.fill_path(&path, &paint(INK), FillRule::Winding, Transform::identity(), None);
        }
    }
}

fn paint(c: [u8; 3]) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color(Color::from_rgba8(c[0], c[1], c[2], 255));
    p
}

/// Cell size in image pixels for a word frame.
pub fn cell(frame: &Frame, zoom: f32) -> (u32, u32) {
    let s = zoom / SS;
    ((frame.w as f32 * s).ceil() as u32, (frame.h as f32 * s).ceil() as u32)
}

/// Font units to image pixels inside a cell at (x0, y0), y pointing down.
fn place(frame: &Frame, zoom: f32, x0: f32, y0: f32) -> impl Fn(Pt) -> Pt + Copy {
    let h = frame.h as f32 / SS;
    let f = *frame;
    move |p: Pt| {
        let q = f.px(p);
        Pt::new(x0 + q.x * zoom, y0 + (h - q.y) * zoom)
    }
}

fn alpha(o: &Outline, frame: &Frame, zoom: f32) -> Pixmap {
    let (w, h) = cell(frame, zoom);
    let mut pix = Pixmap::new(w, h).expect("cell size");
    if let Some(path) = o.path(place(frame, zoom, 0., 0.)) {
        pix.fill_path(&path, &paint([0, 0, 0]), FillRule::Winding, Transform::identity(), None);
    }
    pix
}

pub fn ink(pix: &mut Pixmap, o: &Outline, frame: &Frame, zoom: f32, x0: f32, y0: f32) {
    if let Some(path) = o.path(place(frame, zoom, x0, y0)) {
        pix.fill_path(&path, &paint(INK), FillRule::Winding, Transform::identity(), None);
    }
}

/// Shared ink dark, original-only red, candidate-only blue.
pub fn difference(pix: &mut Pixmap, a: &Outline, b: &Outline, frame: &Frame, zoom: f32, x0: u32, y0: u32) {
    let (oa, ob) = (alpha(a, frame, zoom), alpha(b, frame, zoom));
    let (w, h) = cell(frame, zoom);
    let width = pix.width();
    let data = pix.data_mut();
    for y in 0..h {
        for x in 0..w {
            let i = (y * w + x) as usize;
            let (u, v) = (f32::from(oa.pixels()[i].alpha()) / 255., f32::from(ob.pixels()[i].alpha()) / 255.);
            let both = u.min(v);
            let (ro, rc) = (u - both, v - both);
            let mix = |k: usize| {
                let paper = f32::from(PAPER[k]);
                let c = paper * (1. - both - ro - rc)
                    + f32::from(INK[k]) * both
                    + f32::from(ONLY_ORIGINAL[k]) * ro
                    + f32::from(ONLY_CANDIDATE[k]) * rc;
                c.round().clamp(0., 255.) as u8
            };
            let j = (((y0 + y) * width + x0 + x) * 4) as usize;
            if j + 3 < data.len() {
                data[j] = mix(0);
                data[j + 1] = mix(1);
                data[j + 2] = mix(2);
                data[j + 3] = 255;
            }
        }
    }
}

/// Light fill with the stored points: on-curve green squares, controls
/// orange dots.
pub fn points(pix: &mut Pixmap, o: &Outline, stored: &[(Pt, Kind)], frame: &Frame, zoom: f32, x0: f32, y0: f32) {
    let at = place(frame, zoom, x0, y0);
    if let Some(path) = o.path(at) {
        pix.fill_path(&path, &paint([200, 205, 200]), FillRule::Winding, Transform::identity(), None);
    }
    for &(p, kind) in stored {
        let q = at(p);
        let r = (zoom * 0.55).max(2.);
        let on = kind == Kind::On;
        let shape = if on {
            tiny_skia::Rect::from_xywh(q.x - r, q.y - r, 2. * r, 2. * r).map(PathBuilder::from_rect)
        } else {
            PathBuilder::from_circle(q.x, q.y, r)
        };
        if let Some(s) = shape {
            let c = match kind {
                Kind::On => [20, 150, 60],
                Kind::Quad => [230, 130, 0],
            };
            pix.fill_path(&s, &paint(c), FillRule::Winding, Transform::identity(), None);
        }
    }
}

/// Circles around spots given in frame pixels, to point at failures.
pub fn rings(pix: &mut Pixmap, spots: &[(Pt, f32)], frame: &Frame, zoom: f32, x0: f32, y0: f32) {
    let h = frame.h as f32 / SS;
    let stroke = tiny_skia::Stroke { width: 2., ..Default::default() };
    spots.iter().for_each(|&(at, r)| {
        if let Some(c) = PathBuilder::from_circle(x0 + at.x * zoom, y0 + (h - at.y) * zoom, r * zoom) {
            pix.stroke_path(&c, &paint([240, 160, 0]), &stroke, Transform::identity(), None);
        }
    });
}
