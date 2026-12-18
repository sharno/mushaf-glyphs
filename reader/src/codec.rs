//! QGR3 range decoder. Table offsets and the order of the two axes are
//! part of the file format, including slots unused by the Boxes edition.
use crate::drawing::{Bounds, Node, XY};
use anyhow::{Context, Result, ensure};
use constriction::stream::{
    Decode, model::DefaultContiguousCategoricalEntropyModel as Model, queue::DefaultRangeDecoder,
};

const MOTION: usize = 61 + 129 * 6;
const FAMILIES: usize = 7 * 3 * 3;
pub(super) const EDIT: usize = MOTION + 4 * FAMILIES * 24;
pub(super) const PRIMARY: usize = EDIT + 11;
pub(super) const TAG: usize = PRIMARY + 1;
const COORD: usize = TAG + 256;
pub(super) type Tables = Vec<Model>;
pub(super) fn tables(counts: &[Vec<u32>]) -> Result<Tables> {
    ensure!(counts.len() == COORD + 14 * 20, "wrong table count");
    counts
        .iter()
        .map(|row| {
            ensure!(row.len() == 256, "wrong alphabet");
            let total = row.iter().map(|&x| u64::from(x)).sum::<u64>().max(1);
            // The same integer CDF must be reconstructed on every platform.
            let weights = row.iter().take(255).scan((0u64, 0u64), |(sum, prev), &n| {
                *sum += u64::from(n);
                let end = *sum * ((1 << 24) - 256) / total;
                let weight = end - *prev + 1;
                *prev = end;
                Some(weight as u32)
            });
            Model::from_nonzero_fixed_point_probabilities(weights, true)
                .map_err(|_| anyhow::anyhow!("bad frequencies"))
        })
        .collect::<Result<_>>()
}
type V = [i32; 2];
fn sub(a: V, b: V) -> V {
    [a[0] - b[0], a[1] - b[1]]
}
fn length(a: V) -> i32 {
    a[0] * a[0] + a[1] * a[1]
}
fn unzigzag(u: u32) -> i32 {
    (u >> 1) as i32 ^ -((u & 1) as i32)
}
fn bin(n: i32) -> usize {
    (32 - n.unsigned_abs().leading_zeros()).min(7) as usize
}
struct Axis {
    index: usize,
    sign: i32,
    last: i32,
    max: i32,
}
impl Axis {
    fn near_high(&self) -> bool {
        self.last * 2 > self.max
    }
    fn context(&self) -> usize {
        let distance = self.last.min(self.max - self.last);
        if distance == 0 {
            0
        } else if distance > 8 {
            1
        } else if self.near_high() == (self.sign > 0) {
            2
        } else {
            3
        }
    }
    fn recover(&self, value: u32) -> Result<i32> {
        let p = match value {
            0 | 1 => {
                if self.near_high() == (value == 0) {
                    self.max
                } else {
                    0
                }
            }
            n => self
                .last
                .checked_add(unzigzag(n - 2) * self.sign)
                .context("coordinate overflow")?,
        };
        ensure!((0..=self.max).contains(&p), "outside placement");
        Ok(p)
    }
}
struct State {
    last: V,
    context: usize,
    delta: V,
    origin: V,
    cells: XY,
}
impl State {
    fn start(last: V, cells: XY) -> Self {
        Self {
            last,
            context: 0,
            origin: last,
            delta: [0, 0],
            cells,
        }
    }
    fn next(&self, k: usize, last: V) -> Self {
        let edge = (0..2).any(|j| last[j] == 0 || last[j] == i32::from(self.cells[j]));
        Self {
            last,
            delta: sub(last, self.last),
            context: 1 + (k - 1) * 2 + usize::from(edge),
            ..*self
        }
    }
    fn axes(&self) -> [Axis; 2] {
        // Decode the axis with the larger previous movement first. Its
        // signed step selects the probability table for the other axis.
        let first = usize::from(self.delta[0].abs() < self.delta[1].abs());
        [first, 1 - first].map(|i| Axis {
            index: i,
            last: self.last[i],
            sign: if self.delta[i] < 0 { -1 } else { 1 },
            max: i32::from(self.cells[i]),
        })
    }
    fn family(&self, k: usize) -> usize {
        let [a, b] = self.delta.map(i32::abs);
        let slope = if a.min(b) == 0 {
            0
        } else if 3 * a.min(b) < a.max(b) {
            1
        } else {
            2
        };
        (self.context * 3 + k - 1) * 3 + slope
    }
    fn motion(&self, k: usize, axis: &Axis) -> usize {
        MOTION + (axis.context() * FAMILIES + self.family(k)) * 24
    }
    fn major(&self, k: usize, axis: &Axis) -> usize {
        let [a, b] = self.delta.map(i32::abs);
        self.motion(k, axis) + bin(a.max(b))
    }
    fn minor(&self, k: usize, axis: &Axis, x: i32) -> usize {
        self.motion(k, axis) + 8 + 2 * bin(x) + usize::from(x < 0)
    }
    fn op(&self) -> usize {
        let r = sub(self.origin, self.last);
        let d = length(self.delta);
        let closing = r[0] * self.delta[0] + r[1] * self.delta[1] > 0;
        32 + 4 * self.context
            + 2 * usize::from(i64::from(length(r)) <= 4 * i64::from(d))
            + usize::from(closing)
    }
}
pub(super) struct Decoder<'a> {
    coder: DefaultRangeDecoder,
    tables: &'a [Model],
}
impl<'a> Decoder<'a> {
    pub(super) fn new(body: &[u8], tables: &'a [Model]) -> Result<Self> {
        let (chunks, left) = body.as_chunks::<4>();
        ensure!(left.is_empty(), "truncated stream");
        let coder = DefaultRangeDecoder::from_compressed(
            chunks
                .iter()
                .copied()
                .map(u32::from_le_bytes)
                .collect::<Vec<_>>(),
        )
        .map_err(|_| anyhow::anyhow!("range header"))?;
        Ok(Self { coder, tables })
    }
    pub(super) fn get(&mut self, key: usize) -> Result<u8> {
        Ok(u8::try_from(self.coder.decode_symbol(&self.tables[key])?)?)
    }
    pub(super) fn number(&mut self, key: usize) -> Result<u32> {
        Ok(match self.get(key)? {
            255 => u32::from_le_bytes([self.get(16)?, self.get(17)?, self.get(18)?, self.get(19)?]),
            v => u32::from(v),
        })
    }
    fn point(&mut self, key: usize) -> Result<V> {
        let x = unzigzag(self.number(key)?);
        Ok([x, unzigzag(self.number(key + 1 + bin(x))?)])
    }

    pub(super) fn frame(&mut self, center: Option<Bounds>, primary: bool) -> Result<Bounds> {
        let family = match center {
            None => 6,
            Some([_, _, w, h]) => match w.max(h) {
                ..=500 => 0,
                501..=800 => 1,
                801..=1250 => 2,
                1251..=2000 => 3,
                2001..=3600 => 4,
                _ => 5,
            },
        };
        let base = COORD + 20 * (family * 2 + usize::from(primary));
        let mut frame = center.unwrap_or_default();
        for (i, v) in frame.iter_mut().enumerate() {
            let key = base + 5 * i;
            let code = u16::from_le_bytes([self.get(key + 1)?, self.get(key + 2)?]);
            *v = v.wrapping_add(unzigzag(u32::from(code)) as i16);
        }
        ensure!(frame[2] >= 0 && frame[3] >= 0, "negative contour size");
        Ok(frame)
    }

    pub(super) fn outline(&mut self, cells: XY) -> Result<Vec<Node>> {
        let folded = self.point(20)?;
        let start = std::array::from_fn(|i| {
            if folded[i] < 0 {
                folded[i] + i32::from(cells[i]) + 1
            } else {
                folded[i]
            }
        });
        ensure!(
            (0..2).all(|i| (0..=i32::from(cells[i])).contains(&start[i])),
            "invalid first point"
        );
        let mut nodes = vec![Node {
            xy: start,
            control: false,
        }];
        let mut state = State::start(start, cells);
        while nodes.len() < 100_000 {
            let k = match self.get(state.op())? {
                0 => {
                    // Only explicitly closed contours carry the extra bit
                    // distinguishing a repeated endpoint from an implicit close.
                    if nodes.last() != nodes.first() || self.get(60)? == 0 {
                        nodes.push(nodes[0]);
                    }
                    return Ok(nodes);
                }
                x @ (1 | 2) => usize::from(x),
                _ => anyhow::bail!("invalid outline command"),
            };
            let [major, minor] = state.axes();
            let mut p = [0, 0];
            p[major.index] = major.recover(self.number(state.major(k, &major))?)?;
            p[minor.index] = minor.recover(self.number(state.minor(
                k,
                &minor,
                (p[major.index] - major.last) * major.sign,
            ))?)?;
            let next = state.next(k, p);
            nodes.push(Node {
                xy: next.last,
                control: k == 1,
            });
            state = next;
        }
        anyhow::bail!("path too long")
    }
}
