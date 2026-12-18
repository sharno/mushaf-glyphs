//! Binary masks at 4 subpixels per display pixel, and their connected parts:
//! ink components (letter bodies, dots, marks) and enclosed openings.

use crate::outline::{Outline, Pt};
use crate::source::Scale;

/// Subpixels per display pixel along each axis.
pub const SS: f32 = 4.;
/// Parts under one square display pixel are invisible slivers.
const SPECK: u32 = 16;
/// Room around the original word, in display pixels.
const PAD: f32 = 8.;

/// Maps font units to display pixels relative to one word's raster.
#[derive(Clone, Copy, Debug)]
pub struct Frame {
    pub scale: f32,
    pub origin: Pt,
    pub w: u32,
    pub h: u32,
}
impl Frame {
    pub fn around(outline: &Outline, Scale(scale): Scale) -> Option<Self> {
        let b = outline.bounds()?;
        let origin = Pt::new(
            (b.min.x * scale - PAD).floor(),
            (b.min.y * scale - PAD).floor(),
        );
        let size = |lo: f32, hi: f32| ((hi * scale - lo + PAD) * SS).ceil() as u32 + 1;
        Some(Self {
            scale,
            origin,
            w: size(origin.x, b.max.x),
            h: size(origin.y, b.max.y),
        })
    }
    /// Font units to display pixels.
    pub fn px(&self, p: Pt) -> Pt {
        p * self.scale - self.origin
    }
}

pub struct Mask {
    pub w: u32,
    pub h: u32,
    pub ink: Vec<bool>,
}
impl Mask {
    pub fn of(outline: &Outline, frame: &Frame) -> Self {
        let mut pix = tiny_skia::Pixmap::new(frame.w, frame.h).expect("non-empty frame");
        if let Some(path) = outline.path(|p| frame.px(p) * SS) {
            let paint = tiny_skia::Paint { anti_alias: false, ..Default::default() };
            pix.fill_path(
                &path,
                &paint,
                tiny_skia::FillRule::Winding,
                tiny_skia::Transform::identity(),
                None,
            );
        }
        Self {
            w: frame.w,
            h: frame.h,
            ink: pix.pixels().iter().map(|p| p.alpha() > 0).collect(),
        }
    }
}

/// Connected regions of one kind. `id[i]` is 0 outside every kept region.
pub struct Regions {
    pub id: Vec<u32>,
    pub area: Vec<u32>,
}
impl Regions {
    pub fn count(&self) -> u32 {
        self.area.len() as u32
    }
}

pub struct Parts {
    pub ink: Regions,
    pub holes: Regions,
}

impl Parts {
    /// Grows ink by `grow` subpixels first, closing gaps and openings
    /// narrower than `grow / 2` px. Sub-0.5 px gaps are invisible at display
    /// size, and whether the raster keeps them depends on sampling phase.
    pub fn of(mask: &Mask, grow: u32) -> Self {
        let (w, h) = (mask.w as usize, mask.h as usize);
        let step = |ink: &[bool]| -> Vec<bool> {
            (0..w * h)
                .map(|i| {
                    let (x, y) = (i % w, i / w);
                    ink[i]
                        || (x > 0 && ink[i - 1])
                        || (x + 1 < w && ink[i + 1])
                        || (y > 0 && ink[i - w])
                        || (y + 1 < h && ink[i + w])
                })
                .collect()
        };
        let grown = (0..grow).fold(mask.ink.clone(), |ink, _| step(&ink));
        // Ink joins diagonally; background does not, so a diagonal ink touch
        // still closes an opening. This is the usual complementary pairing.
        let ink = flood(w, h, |i| grown[i], true);
        let bg = flood(w, h, |i| !grown[i], false);
        // Size parts by their real ink, so a hairline that growing turned
        // into a blob is still dropped as a sliver.
        let real = ink.id.iter().zip(&mask.ink).fold(vec![0u32; ink.area.len()], |mut a, (&k, &on)| {
            if on && k != 0 {
                a[k as usize - 1] += 1;
            }
            a
        });
        let ink = Regions { id: ink.id, area: real };
        let border: Vec<bool> = {
            let mut b = vec![false; bg.area.len() + 1];
            let edge = (0..w).flat_map(|x| [x, (h - 1) * w + x]);
            let sides = (0..h).flat_map(|y| [y * w, y * w + w - 1]);
            edge.chain(sides).for_each(|i| b[bg.id[i] as usize] = true);
            b
        };
        let holes = keep(bg, |r| !border[r as usize]);
        Self {
            ink: keep(ink, |_| true),
            holes,
        }
    }
}

/// Labels regions 1..=n; drops specks and regions failing `want`, renumbering.
fn keep(r: Regions, want: impl Fn(u32) -> bool) -> Regions {
    let mut map = vec![0u32; r.area.len() + 1];
    let mut area = Vec::new();
    for (k, &a) in r.area.iter().enumerate() {
        let label = k as u32 + 1;
        if a >= SPECK && want(label) {
            area.push(a);
            map[label as usize] = area.len() as u32;
        }
    }
    Regions {
        id: r.id.iter().map(|&i| map[i as usize]).collect(),
        area,
    }
}

fn flood(w: usize, h: usize, on: impl Fn(usize) -> bool, diagonal: bool) -> Regions {
    let mut id = vec![0u32; w * h];
    let mut area = Vec::new();
    let mut stack = Vec::new();
    for seed in 0..w * h {
        if id[seed] != 0 || !on(seed) {
            continue;
        }
        let label = area.len() as u32 + 1;
        let mut n = 0;
        id[seed] = label;
        stack.push(seed);
        while let Some(i) = stack.pop() {
            n += 1;
            let (x, y) = ((i % w) as isize, (i / w) as isize);
            for dy in -1isize..=1 {
                for dx in -1isize..=1 {
                    if (dx == 0 && dy == 0) || (!diagonal && dx != 0 && dy != 0) {
                        continue;
                    }
                    let (nx, ny) = (x + dx, y + dy);
                    if nx < 0 || ny < 0 || nx >= w as isize || ny >= h as isize {
                        continue;
                    }
                    let j = ny as usize * w + nx as usize;
                    if id[j] == 0 && on(j) {
                        id[j] = label;
                        stack.push(j);
                    }
                }
            }
        }
        area.push(n);
    }
    Regions { id, area }
}
