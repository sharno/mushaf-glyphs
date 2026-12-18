//! Shared shapes, local point corrections and individually coded contours.
use crate::codec::{Decoder, EDIT, PRIMARY, TAG};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use tiny_skia::{Path, PathBuilder, Point};

pub(super) type XY = [i16; 2];
pub(super) type Bounds = [i16; 4];

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Node {
    pub xy: [i32; 2],
    pub control: bool,
}

#[derive(Deserialize)]
#[serde(try_from = "Vec<[i32;2]>")]
struct Contour(Vec<Node>);
impl TryFrom<Vec<[i32; 2]>> for Contour {
    type Error = anyhow::Error;
    fn try_from(deltas: Vec<[i32; 2]>) -> Result<Self> {
        // The low bit of dx distinguishes a quadratic control from an endpoint.
        let mut p = [0_i32; 2];
        let nodes = deltas
            .into_iter()
            .map(|[dx, dy]| {
                p = [
                    p[0].checked_add(dx >> 1).context("x overflow")?,
                    p[1].checked_add(dy).context("y overflow")?,
                ];
                Ok(Node {
                    xy: p,
                    control: dx & 1 != 0,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        ensure!(!nodes.is_empty(), "empty contour");
        Ok(Self(nodes))
    }
}

#[derive(Deserialize)]
struct Shape {
    grid: XY,
    points: Contour,
}
#[derive(Deserialize)]
pub(super) struct Exact(Vec<Contour>);
#[derive(Deserialize)]
enum Extra {
    Heading(Exact),
    Marker {
        origin: XY,
        parts: Vec<(u16, Bounds)>,
    },
}
#[derive(Deserialize)]
struct Ornaments {
    templates: Vec<(Shape, Bounds)>,
    items: Vec<Extra>,
}
// Other QGR3 variants share the file signature but use different box coding.
#[derive(Deserialize)]
enum Mode {
    Boxes,
}
#[derive(Deserialize)]
pub(super) struct Artwork {
    library: Vec<Shape>,
    ornaments: Ornaments,
    centers: Vec<Bounds>,
    _mode: Mode,
}

fn draw(path: &mut PathBuilder, nodes: &[Node], frame: Bounds, grid: XY) -> Result<()> {
    let [x, y, w, h] = frame.map(|n| f32::from(n) * 0.5);
    let [gx, gy] = grid.map(f32::from);
    ensure!(gx > 0. && gy > 0., "invalid contour grid");
    let mut control: Option<Point> = None;
    for (i, node) in nodes.iter().enumerate() {
        let [a, b] = node.xy;
        let p = Point::from_xy(x + w * a as f32 / gx, y + h * b as f32 / gy);
        if i == 0 {
            path.move_to(p.x, p.y);
        } else if node.control {
            control = Some(p);
        } else if let Some(c) = control.take() {
            path.quad_to(c.x, c.y, p.x, p.y);
        } else {
            path.line_to(p.x, p.y);
        }
    }
    path.close();
    Ok(())
}

impl Exact {
    pub(super) fn path(&self) -> Result<Path> {
        let mut path = PathBuilder::new();
        for line in &self.0 {
            draw(&mut path, &line.0, [0, 0, 1, 1], [1, 1])?;
        }
        path.finish().context("empty heading or basmala")
    }
}

const STEP: i32 = 16;

// Interior anchors at 1/3 and 2/3 vary independently. Pin both ends
// so stretching the joining stroke cannot extend the component box.
fn weights(x: i32, w: i32) -> [f32; 2] {
    let t = 3. * x as f32 / w as f32;
    [1., 2.].map(|c| (1. - (t - c).abs()).max(0.))
}
fn axis(x: i32, w: i32, size: i32, params: [i8; 2]) -> i32 {
    let [a, b] = weights(x, w);
    let shift = STEP as f32 * (a * f32::from(params[0]) + b * f32::from(params[1]));
    ((x as f32 * size as f32 / w as f32 + shift).round() as i32).clamp(0, size)
}

fn adjusted(
    r: &mut Decoder<'_>,
    shape: &Shape,
    center: Bounds,
    primary: bool,
    path: &mut PathBuilder,
) -> Result<()> {
    let mut warp = [0; 4];
    if r.get(EDIT + 2)? != 0 {
        for (i, v) in warp.iter_mut().enumerate() {
            *v = r.get(EDIT + 3 + i)?.cast_signed();
        }
    }
    // Edits precede the box on the wire, but are applied after stretching.
    let count = r.number(EDIT + 7)?;
    ensure!(count <= 32, "too many point corrections");
    let mut edits = [(0usize, [0; 2]); 32];
    let mut index = 0usize;
    let used = &mut edits[..usize::try_from(count)?];
    for edit in used.iter_mut() {
        index = index
            .checked_add(usize::try_from(r.number(EDIT + 8)?)?)
            .context("point overflow")?;
        *edit = (
            index,
            [r.get(EDIT + 9)?, r.get(EDIT + 10)?].map(|v| STEP * i32::from(v.cast_signed())),
        );
    }
    let frame = r.frame(Some(center), primary)?;
    let [_, _, w, h] = frame;
    ensure!(w > 0 && h > 0, "empty warped contour");
    let [a, b, c, d] = warp;
    let [gx, gy] = shape.grid.map(i32::from);
    let mut nodes = shape
        .points
        .0
        .iter()
        .map(|node| {
            let [x, y] = node.xy;
            Node {
                xy: [
                    axis(x, gx, i32::from(w), [a, b]),
                    axis(y, gy, i32::from(h), [c, d]),
                ],
                ..*node
            }
        })
        .collect::<Vec<_>>();
    for &(i, [dx, dy]) in used.iter() {
        let node = nodes.get_mut(i).context("unknown correction point")?;
        node.xy[0] += dx;
        node.xy[1] += dy;
    }
    let first = *nodes.first().context("empty shape")?;
    *nodes.last_mut().context("empty shape")? = first;
    draw(path, &nodes, frame, [w, h])
}

impl Artwork {
    pub(super) fn check(&self) -> Result<()> {
        ensure!(
            self.centers.len() == self.library.len(),
            "missing shape centers"
        );
        ensure!(
            self.library.iter().all(|s| s.grid.iter().all(|&v| v > 0)),
            "empty shape grid"
        );
        Ok(())
    }
    pub(super) fn extra(&self, r: &mut Decoder<'_>, index: &mut usize) -> Result<Path> {
        ensure!(r.number(0)? == 0, "expected ornament");
        let item = self
            .ornaments
            .items
            .get(*index)
            .context("missing ornament")?;
        *index += 1;
        match item {
            Extra::Heading(heading) => heading.path(),
            Extra::Marker { origin, parts } => {
                let mut path = PathBuilder::new();
                for &(id, delta) in parts {
                    let (shape, base) = self
                        .ornaments
                        .templates
                        .get(usize::from(id))
                        .context("missing marker shape")?;
                    let mut frame: Bounds = std::array::from_fn(|j| base[j].wrapping_add(delta[j]));
                    frame[0] = frame[0].wrapping_add(origin[0]);
                    frame[1] = frame[1].wrapping_add(origin[1]);
                    draw(&mut path, &shape.points.0, frame, shape.grid)?;
                }
                path.finish().context("empty marker")
            }
        }
    }

    fn component(
        &self,
        r: &mut Decoder<'_>,
        tag: u8,
        primary: bool,
        path: &mut PathBuilder,
    ) -> Result<()> {
        let id = match tag {
            0 | 1 => {
                let frame = r.frame(None, primary)?;
                let [_, _, w, h] = frame;
                let cells = if tag == 0 {
                    [w, h].map(|v| ((i32::from(v) + 13) / 26).clamp(16, 3000) as i16)
                } else {
                    [w, h]
                };
                let nodes = r.outline(cells)?;
                return draw(path, &nodes, frame, cells.map(|v| v.max(1)));
            }
            254 => u16::from_be_bytes([r.get(EDIT)?, r.get(EDIT + 1)?]),
            255 => u16::from_le_bytes([r.get(12)?, r.get(13)?]),
            value => u16::from(value) - 2,
        };
        let i = usize::from(id);
        let shape = self.library.get(i).context("unknown shape")?;
        let center = self.centers[i];
        if tag == 254 {
            adjusted(r, shape, center, primary, path)
        } else {
            draw(
                path,
                &shape.points.0,
                r.frame(Some(center), primary)?,
                shape.grid,
            )
        }
    }

    pub(super) fn word(&self, r: &mut Decoder<'_>) -> Result<Path> {
        let count = r.number(0)?;
        let primary = u32::from(r.get(PRIMARY)?);
        ensure!(primary < count && count < 5000, "invalid contour count");
        // The largest contour was coded first. Insert it at its original
        // position while streaming the other contours into one path.
        let mut tag = r.get(TAG)?;
        let mut main = PathBuilder::new();
        self.component(r, tag, true, &mut main)?;
        let main = main.finish().context("empty primary contour")?;
        let mut word = PathBuilder::new();
        for i in 0..count {
            if i == primary {
                word.push_path(&main);
            } else {
                tag = r.get(TAG + usize::from(tag))?;
                self.component(r, tag, false, &mut word)?;
            }
        }
        word.finish().context("empty word")
    }
}
