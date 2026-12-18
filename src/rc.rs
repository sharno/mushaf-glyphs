//! Adaptive binary range coder (the LZMA design) and the integer models
//! built on it.
//!
//! Every model is written once against `Coder`: the encoder passes the real
//! value and the decoder passes a dummy and reads the value back, so the two
//! directions cannot drift apart.

const TOP: u32 = 1 << 24;
const BITS: u32 = 12;
const ONE: u32 = 1 << BITS;
/// Adaptation speed: each bit moves its probability by 1/2^SHIFT.
const SHIFT: u32 = 5;
const SLOW: u32 = 7;

/// Probability that the next bit is 0, out of `ONE`: the mean of a fast
/// and a slow estimate, so it settles quickly and then stays precise.
/// `seen` counts zeros and ones when a `Tally` runs over the data, to train
/// the starting probabilities that random access needs.
#[derive(Clone, Copy, Debug)]
pub struct Prob {
    fast: u16,
    slow: u16,
    seen: [u32; 2],
    /// Bits spent on this probability when a `Cost` runs over the data.
    spent: f64,
}
impl Default for Prob {
    fn default() -> Self {
        Prob::starting((ONE / 2) as u16)
    }
}
/// A starting probability, quantized to a byte for storage.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Prior(pub u8);
impl Prior {
    fn prob(self) -> u16 {
        (self.0 as u32 * (ONE / 256) + ONE / 512) as u16
    }
}
impl Prob {
    fn starting(p: u16) -> Self {
        Prob { fast: p, slow: p, seen: [0, 0], spent: 0. }
    }
    pub fn from_prior(p: Prior) -> Self {
        Prob::starting(p.prob())
    }
    /// The tallied share of zeros, once at least `min` bits were seen.
    pub fn prior(self, min: u32) -> Option<Prior> {
        let n = self.seen[0] + self.seen[1];
        (n >= min).then(|| Prior(((self.seen[0] as u64 * 256 / n as u64) as u32).min(255) as u8))
    }
    fn get(self) -> u32 {
        (self.fast as u32 + self.slow as u32) / 2
    }
    fn update(&mut self, bit: bool) {
        let step = |p: u16, shift: u32| if bit { p - (p >> shift) } else { p + ((ONE - p as u32) >> shift) as u16 };
        self.fast = step(self.fast, SHIFT - 1);
        self.slow = step(self.slow, SLOW);
    }
}

pub trait Coder {
    /// Codes one bit: the encoder writes `bit` and returns it, the decoder
    /// ignores it and returns what it reads.
    fn bit(&mut self, p: &mut Prob, bit: bool) -> bool;
}

/// Counts each probability's bits without writing anything.
pub struct Tally;
impl Coder for Tally {
    fn bit(&mut self, p: &mut Prob, bit: bool) -> bool {
        p.seen[bit as usize] += 1;
        p.update(bit);
        bit
    }
}

/// Adapts like the encoder and adds each bit's cost to its probability,
/// to see where the bits go.
pub struct Cost;
impl Coder for Cost {
    fn bit(&mut self, p: &mut Prob, bit: bool) -> bool {
        let zero = p.get() as f64 / ONE as f64;
        p.spent -= if bit { 1. - zero } else { zero }.log2();
        p.update(bit);
        bit
    }
}
impl Prob {
    pub fn spent(self) -> f64 {
        self.spent
    }
}

/// Every probability of a model, in a fixed order.
pub trait Visit {
    fn visit(&mut self, f: &mut dyn FnMut(&mut Prob));
}
impl Visit for Prob {
    fn visit(&mut self, f: &mut dyn FnMut(&mut Prob)) {
        f(self)
    }
}
impl<T: Visit> Visit for [T] {
    fn visit(&mut self, f: &mut dyn FnMut(&mut Prob)) {
        self.iter_mut().for_each(|x| x.visit(f))
    }
}
impl<T: Visit, const N: usize> Visit for [T; N] {
    fn visit(&mut self, f: &mut dyn FnMut(&mut Prob)) {
        self.as_mut_slice().visit(f)
    }
}
impl<T: Visit> Visit for Vec<T> {
    fn visit(&mut self, f: &mut dyn FnMut(&mut Prob)) {
        self.as_mut_slice().visit(f)
    }
}
impl Visit for Uint {
    fn visit(&mut self, f: &mut dyn FnMut(&mut Prob)) {
        self.class.visit(f);
        self.mant.visit(f);
        f(&mut self.raw)
    }
}
impl Visit for Int {
    fn visit(&mut self, f: &mut dyn FnMut(&mut Prob)) {
        f(&mut self.zero);
        f(&mut self.sign);
        self.mag.visit(f)
    }
}
impl Visit for Flag {
    fn visit(&mut self, f: &mut dyn FnMut(&mut Prob)) {
        f(&mut self.0)
    }
}

pub struct Encoder {
    low: u64,
    range: u32,
    cache: u8,
    pending: u64,
    out: Vec<u8>,
}
impl Default for Encoder {
    fn default() -> Self {
        Self { low: 0, range: u32::MAX, cache: 0, pending: 1, out: Vec::new() }
    }
}
impl Encoder {
    /// LZMA's carry handling: a byte is held back while later carries may
    /// still change it, along with any run of 0xFF bytes after it.
    fn shift_low(&mut self) {
        if (self.low as u32) < 0xFF00_0000 || (self.low >> 32) != 0 {
            let carry = (self.low >> 32) as u8;
            self.out.push(self.cache.wrapping_add(carry));
            self.out.extend(std::iter::repeat_n(0xFFu8.wrapping_add(carry), (self.pending - 1) as usize));
            self.pending = 0;
            self.cache = (self.low >> 24) as u8;
        }
        self.pending += 1;
        self.low = (self.low & 0x00FF_FFFF) << 8;
    }
    pub fn finish(mut self) -> Vec<u8> {
        (0..5).for_each(|_| self.shift_low());
        self.out
    }
}
impl Coder for Encoder {
    fn bit(&mut self, p: &mut Prob, bit: bool) -> bool {
        let bound = (self.range >> BITS) * p.get();
        if bit {
            self.low += bound as u64;
            self.range -= bound;
        } else {
            self.range = bound;
        }
        p.update(bit);
        while self.range < TOP {
            self.range <<= 8;
            self.shift_low();
        }
        bit
    }
}

pub struct Decoder<'a> {
    code: u32,
    range: u32,
    data: &'a [u8],
    pos: usize,
}
impl<'a> Decoder<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        let mut d = Self { code: 0, range: u32::MAX, data, pos: 0 };
        // The encoder's first byte is always zero.
        (0..5).for_each(|_| d.code = (d.code << 8) | d.byte() as u32);
        d
    }
    /// Past the end the stream reads as zeros, which the encoder's flush
    /// guarantees are never needed for a real symbol.
    fn byte(&mut self) -> u8 {
        let b = self.data.get(self.pos).copied().unwrap_or(0);
        self.pos += 1;
        b
    }
}
impl Coder for Decoder<'_> {
    fn bit(&mut self, p: &mut Prob, _: bool) -> bool {
        let bound = (self.range >> BITS) * p.get();
        let bit = self.code >= bound;
        if bit {
            self.code -= bound;
            self.range -= bound;
        } else {
            self.range = bound;
        }
        p.update(bit);
        while self.range < TOP {
            self.range <<= 8;
            self.code = (self.code << 8) | self.byte() as u32;
        }
        bit
    }
}

/// Magnitude classes: enough for every u32.
const CLASSES: usize = 33;
/// Mantissa bits below this class get their own adaptive probabilities.
const MODELLED: usize = 6;

/// Unsigned integers as Exp-Golomb: unary class, then mantissa bits.
#[derive(Clone, Debug)]
pub struct Uint {
    class: [Prob; CLASSES],
    /// Mantissa of class k: a bit tree over its top bits.
    mant: Vec<Vec<Prob>>,
    raw: Prob,
}
impl Default for Uint {
    fn default() -> Self {
        Self {
            class: [Prob::default(); CLASSES],
            mant: (0..CLASSES).map(|k| vec![Prob::default(); 1 << k.min(MODELLED)]).collect(),
            raw: Prob::default(),
        }
    }
}
impl Uint {
    pub fn code(&mut self, c: &mut impl Coder, v: u32) -> u32 {
        // v + 1 has class k = floor(log2(v + 1)); the class's k low bits follow.
        let w = v as u64 + 1;
        let k = 63 - w.leading_zeros() as usize;
        let class = (0..CLASSES - 1).take_while(|&i| c.bit(&mut self.class[i], k > i)).count();
        let tree = &mut self.mant[class];
        let modelled = class.min(MODELLED);
        let top = (0..modelled).fold(1usize, |node, j| {
            let b = (w >> (class - 1 - j)) & 1 == 1;
            (node << 1) | c.bit(&mut tree[node], b) as usize
        });
        let low = (modelled..class).fold(top as u64, |acc, j| {
            let b = (w >> (class - 1 - j)) & 1 == 1;
            (acc << 1) | c.bit(&mut self.raw, b) as u64
        });
        (low - 1) as u32
    }
}

/// Signed integers: zero flag, sign, then magnitude - 1.
#[derive(Clone, Debug, Default)]
pub struct Int {
    zero: Prob,
    sign: Prob,
    mag: Uint,
}
impl Int {
    pub fn code(&mut self, c: &mut impl Coder, v: i32) -> i32 {
        if c.bit(&mut self.zero, v == 0) {
            return 0;
        }
        let negative = c.bit(&mut self.sign, v < 0);
        let m = self.mag.code(c, v.unsigned_abs() - 1) as i32 + 1;
        if negative { -m } else { m }
    }
}

/// A bit with its own probability.
#[derive(Clone, Copy, Debug, Default)]
pub struct Flag(Prob);
impl Flag {
    pub fn code(&mut self, c: &mut impl Coder, b: bool) -> bool {
        c.bit(&mut self.0, b)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let values: Vec<i32> = (0..5000).map(|i: i32| ((i * 7919) % 2001 - 1000) * (i % 7) + (i % 3)).chain([i32::MAX / 4, -(1 << 22), 0, 1, -1]).collect();
        let mut e = Encoder::default();
        let (mut m, mut f) = (Int::default(), Flag::default());
        values.iter().for_each(|&v| {
            m.code(&mut e, v);
            f.code(&mut e, v > 0);
        });
        let bytes = e.finish();
        let mut d = Decoder::new(&bytes);
        let (mut m, mut f) = (Int::default(), Flag::default());
        let back: Vec<i32> = values
            .iter()
            .map(|&v| {
                let x = m.code(&mut d, 0);
                assert_eq!(f.code(&mut d, false), v > 0);
                x
            })
            .collect();
        assert_eq!(back, values);
    }
}
