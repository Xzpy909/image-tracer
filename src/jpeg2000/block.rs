//! Decodes the coefficients of a code-block, one plane of bits after the other.

use super::mq::{Arithmetic, Context, Plain};

/// How the blocks of a component are coded, as in the file.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Style(pub u8);

impl Style {
    /// Some passes are plain bits.
    pub fn has_plain_passes(self) -> bool {
        self.0 & 1 != 0
    }
    /// What was learned is forgotten after each pass.
    fn forgets(self) -> bool {
        self.0 & 2 != 0
    }
    /// Each pass has data of its own.
    pub fn has_separate_passes(self) -> bool {
        self.0 & 4 != 0
    }
    /// Stripes do not depend on the next one.
    pub fn has_separate_stripes(self) -> bool {
        self.0 & 8 != 0
    }
    /// High-Throughput JPEG 2000, which has other passes.
    pub fn is_fast(self) -> bool {
        self.0 & 0x40 != 0
    }
    /// Each plane ends with a mark that shows damage.
    fn has_marks(self) -> bool {
        self.0 & 32 != 0
    }
}

/// Which frequencies a band has, horizontally and vertically.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    LowLow,
    HighLow,
    LowHigh,
    HighHigh,
}

// What is known about a coefficient. The first bits are about its neighbors: whether they
// are not zero, and whether they are negative.
const NORTH: u16 = 1;
const SOUTH: u16 = 1 << 1;
const WEST: u16 = 1 << 2;
const EAST: u16 = 1 << 3;
const NORTH_WEST: u16 = 1 << 4;
const NORTH_EAST: u16 = 1 << 5;
const SOUTH_WEST: u16 = 1 << 6;
const SOUTH_EAST: u16 = 1 << 7;
const NEIGHBORS: u16 = 0xFF;
const NORTH_NEGATIVE: u16 = 1 << 8;
const SOUTH_NEGATIVE: u16 = 1 << 9;
const WEST_NEGATIVE: u16 = 1 << 10;
const EAST_NEGATIVE: u16 = 1 << 11;
/// The coefficient itself is not zero.
pub const FOUND: u16 = 1 << 12;
pub const NEGATIVE: u16 = 1 << 13;
/// It had its turn in this plane.
pub const DONE: u16 = 1 << 14;
/// It got more bits after its first one.
const REFINED: u16 = 1 << 15;

const BELOW: u16 = SOUTH | SOUTH_WEST | SOUTH_EAST | SOUTH_NEGATIVE;

const RUN: usize = 17;
const UNIFORM: usize = 18;

const FRESH: [Context; 19] = {
    let mut contexts = [Context::new(0); 19];
    contexts[0] = Context::new(4);
    contexts[RUN] = Context::new(3);
    contexts[UNIFORM] = Context::new(46);
    contexts
};

/// The context for whether a coefficient is not zero, by its neighbors (table D.1).
const fn zero_contexts(kind: Kind) -> [u8; 256] {
    let mut table = [0; 256];
    let mut i = 0;
    while i < 256 {
        let flags = i as u16;
        let beside = (flags & WEST != 0) as u8 + (flags & EAST != 0) as u8;
        let above = (flags & NORTH != 0) as u8 + (flags & SOUTH != 0) as u8;
        let diagonal = (flags >> 4).count_ones() as u8;
        let (h, v) = match kind {
            Kind::HighLow => (above, beside),
            _ => (beside, above),
        };
        table[i] = match kind {
            Kind::HighHigh => match (diagonal, h + v) {
                (0, 0) => 0,
                (0, 1) => 1,
                (0, _) => 2,
                (1, 0) => 3,
                (1, 1) => 4,
                (1, _) => 5,
                (2, 0) => 6,
                (2, _) => 7,
                _ => 8,
            },
            _ => match (h, v, diagonal) {
                (0, 0, 0) => 0,
                (0, 0, 1) => 1,
                (0, 0, _) => 2,
                (0, 1, _) => 3,
                (0, _, _) => 4,
                (1, 0, 0) => 5,
                (1, 0, _) => 6,
                (1, _, _) => 7,
                _ => 8,
            },
        };
        i += 1;
    }
    table
}

static LOW: [u8; 256] = zero_contexts(Kind::LowLow);
static HIGH_LOW: [u8; 256] = zero_contexts(Kind::HighLow);
static HIGH_HIGH: [u8; 256] = zero_contexts(Kind::HighHigh);

/// Decodes blocks, and keeps its memory for the next one.
#[derive(Default)]
pub struct BlockDecoder {
    pub width: usize,
    pub height: usize,
    /// With a border of one on each side.
    pub flags: Vec<u16>,
    /// Twice the absolute values, plus one half of the last plane that is known.
    pub values: Vec<u32>,
}

impl BlockDecoder {
    /// Starts a block, with all coefficients zero.
    pub fn start(&mut self, width: usize, height: usize) {
        (self.width, self.height) = (width, height);
        self.flags.clear();
        self.flags.resize((width + 2) * (height + 2), 0);
        self.values.clear();
        self.values.resize(width * height, 0);
    }

    /// Decodes a block with so many planes, up to 31. Each segment has the number of its
    /// passes and its data.
    pub fn decode<'a>(
        &mut self,
        (width, height): (usize, usize),
        kind: Kind,
        style: Style,
        planes: u32,
        segments: impl Iterator<Item = (u32, &'a [u8])>,
    ) {
        self.start(width, height);
        let zeros = match kind {
            Kind::LowLow | Kind::LowHigh => &LOW,
            Kind::HighLow => &HIGH_LOW,
            Kind::HighHigh => &HIGH_HIGH,
        };
        let mut contexts = FRESH;
        // The first plane has only the last of the three passes.
        let mut pass = 2;
        for (count, data) in segments {
            let mut coder = Arithmetic::new(data);
            let mut plain = Plain::new(data);
            for _ in 0..count {
                let done = pass / 3;
                if done >= planes {
                    return;
                }
                let plane = planes - 1 - done;
                let is_plain = style.has_plain_passes() && pass >= 12;
                match pass % 3 {
                    0 if is_plain => self.find(plane, style, |_| plain.bit(), None),
                    0 => {
                        let decode = |c: usize| coder.decode(&mut contexts[c]);
                        self.find(plane, style, decode, Some(zeros));
                    }
                    1 if is_plain => self.refine(plane, style, |_| plain.bit()),
                    1 => self.refine(plane, style, |c| coder.decode(&mut contexts[c])),
                    _ => {
                        self.clean_up(plane, style, &mut coder, &mut contexts, zeros);
                        if style.has_marks() {
                            for _ in 0..4 {
                                coder.decode(&mut contexts[UNIFORM]);
                            }
                        }
                    }
                }
                if style.forgets() {
                    contexts = FRESH;
                }
                pass += 1;
            }
        }
    }

    /// The rows of the block: twice the absolute values and whether they are negative.
    pub fn rows(&self) -> impl Iterator<Item = impl Iterator<Item = (u32, bool)> + '_> + '_ {
        let flags = self.flags.chunks_exact(self.width + 2).skip(1);
        self.values.chunks_exact(self.width).zip(flags).map(|(values, flags)| {
            values.iter().zip(&flags[1..]).map(|(&value, flags)| (value, flags & NEGATIVE != 0))
        })
    }

    /// What is known about the coefficient, without what must not be used.
    #[inline]
    fn known(&self, at: usize, y: usize, style: Style) -> u16 {
        let flags = self.flags[at];
        if style.has_separate_stripes() && y % 4 == 3 {
            flags & !BELOW
        } else {
            flags
        }
    }

    /// The first pass: coefficients that are likely to become more than zero. Plain bits
    /// have no contexts.
    #[inline]
    fn find(
        &mut self,
        plane: u32,
        style: Style,
        mut decode: impl FnMut(usize) -> bool,
        zeros: Option<&[u8; 256]>,
    ) {
        let stride = self.width + 2;
        for top in (0..self.height).step_by(4) {
            for x in 0..self.width {
                for y in top..(top + 4).min(self.height) {
                    let at = (y + 1) * stride + x + 1;
                    let flags = self.known(at, y, style);
                    if flags & NEIGHBORS == 0 || flags & FOUND != 0 {
                        continue;
                    }
                    let context = zeros.map_or(0, |zeros| zeros[(flags & NEIGHBORS) as usize]);
                    if decode(context as usize) {
                        let negative = if zeros.is_some() {
                            let (context, flip) = sign_context(flags);
                            decode(context) != flip
                        } else {
                            decode(0)
                        };
                        self.set(at, x, y, plane, negative);
                    }
                    self.flags[at] |= DONE;
                }
            }
        }
    }

    /// The second pass: one more bit for the coefficients that were found before.
    #[inline]
    fn refine(&mut self, plane: u32, style: Style, mut decode: impl FnMut(usize) -> bool) {
        let stride = self.width + 2;
        let (one, half) = (2 << plane, 1 << plane);
        for top in (0..self.height).step_by(4) {
            for x in 0..self.width {
                for y in top..(top + 4).min(self.height) {
                    let at = (y + 1) * stride + x + 1;
                    let flags = self.known(at, y, style);
                    if flags & (FOUND | DONE) != FOUND {
                        continue;
                    }
                    let context = match flags {
                        _ if flags & REFINED != 0 => 16,
                        _ if flags & NEIGHBORS != 0 => 15,
                        _ => 14,
                    };
                    let bit = decode(context);
                    let value = &mut self.values[y * self.width + x];
                    *value = *value & !one | if bit { one } else { 0 } | half;
                    self.flags[at] |= REFINED;
                }
            }
        }
    }

    /// The third pass: all others.
    fn clean_up(
        &mut self,
        plane: u32,
        style: Style,
        coder: &mut Arithmetic,
        contexts: &mut [Context; 19],
        zeros: &[u8; 256],
    ) {
        let stride = self.width + 2;
        for top in (0..self.height).step_by(4) {
            let bottom = (top + 4).min(self.height);
            for x in 0..self.width {
                let mut first = top;
                let mut is_found = false;
                let is_quiet = |y| {
                    let at = (y + 1) * stride + x + 1;
                    self.known(at, y, style) & (NEIGHBORS | FOUND | DONE) == 0
                };
                if bottom - top == 4 && (top..bottom).all(is_quiet) {
                    if !coder.decode(&mut contexts[RUN]) {
                        continue;
                    }
                    first += (coder.decode(&mut contexts[UNIFORM]) as usize) << 1;
                    first += coder.decode(&mut contexts[UNIFORM]) as usize;
                    is_found = true;
                }
                for y in first..bottom {
                    let at = (y + 1) * stride + x + 1;
                    let flags = self.known(at, y, style);
                    if flags & (FOUND | DONE) == 0 {
                        let context = zeros[(flags & NEIGHBORS) as usize] as usize;
                        if is_found || coder.decode(&mut contexts[context]) {
                            let (context, flip) = sign_context(flags);
                            let negative = coder.decode(&mut contexts[context]) != flip;
                            self.set(at, x, y, plane, negative);
                        }
                    }
                    is_found = false;
                    self.flags[at] &= !DONE;
                }
            }
        }
    }

    /// Notes that a coefficient is not zero, and tells its neighbors.
    #[inline]
    fn set(&mut self, at: usize, x: usize, y: usize, plane: u32, negative: bool) {
        self.values[y * self.width + x] = 3 << plane;
        let stride = self.width + 2;
        let sign = |flag| if negative { flag } else { 0 };
        let above = &mut self.flags[at - stride - 1..][..3];
        above[0] |= SOUTH_EAST;
        above[1] |= SOUTH | sign(SOUTH_NEGATIVE);
        above[2] |= SOUTH_WEST;
        let row = &mut self.flags[at - 1..][..3];
        row[0] |= EAST | sign(EAST_NEGATIVE);
        row[1] |= FOUND | sign(NEGATIVE);
        row[2] |= WEST | sign(WEST_NEGATIVE);
        let below = &mut self.flags[at + stride - 1..][..3];
        below[0] |= NORTH_EAST;
        below[1] |= NORTH | sign(NORTH_NEGATIVE);
        below[2] |= NORTH_WEST;
    }
}

/// The context of a sign, and whether the sign is stored the other way around (table D.3).
#[inline]
fn sign_context(flags: u16) -> (usize, bool) {
    let one = |found, negative| match (flags & found != 0, flags & negative != 0) {
        (false, _) => 0,
        (true, false) => 1,
        (true, true) => -1,
    };
    let beside = (one(WEST, WEST_NEGATIVE) + one(EAST, EAST_NEGATIVE)).clamp(-1, 1);
    let above = (one(NORTH, NORTH_NEGATIVE) + one(SOUTH, SOUTH_NEGATIVE)).clamp(-1, 1);
    match (beside, above) {
        (1, 1) => (13, false),
        (1, 0) => (12, false),
        (1, _) => (11, false),
        (0, 1) => (10, false),
        (0, 0) => (9, false),
        (0, _) => (10, true),
        (_, 1) => (11, true),
        (_, 0) => (12, true),
        _ => (13, true),
    }
}
