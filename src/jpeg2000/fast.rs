//! Decodes code-blocks of High-Throughput JPEG 2000 (ITU-T T.814).
//!
//! One pass has all bits of the coefficients down to some plane. Up to two others add the next
//! plane: one for coefficients beside those that are not zero, and one for these themselves.

use super::block::{BlockDecoder, DONE, FOUND, NEGATIVE};
use super::fast_codes::CODES;
use crate::DecodeError;

const DAMAGED: DecodeError = DecodeError::Invalid("code-block");

/// Reads bits, the lowest of each byte first. After a byte of ones, the next one has only 7 bits.
struct Forward<'a> {
    data: std::slice::Iter<'a, u8>,
    /// What comes after the end.
    fill: u8,
    buffer: u64,
    count: u32,
    last: u8,
}

impl<'a> Forward<'a> {
    fn new(data: &'a [u8], fill: u8) -> Self {
        Forward { data: data.iter(), fill, buffer: 0, count: 0, last: 0 }
    }

    /// The next bits, up to 56.
    #[inline]
    fn read(&mut self, count: u32) -> u64 {
        if self.count < count {
            while self.count <= 56 {
                let byte = self.data.next().copied().unwrap_or(self.fill);
                self.buffer |= (byte as u64) << self.count;
                self.count += if self.last == 0xFF { 7 } else { 8 };
                self.last = byte;
            }
        }
        let value = self.buffer & ((1 << count) - 1);
        self.buffer >>= count;
        self.count -= count;
        value
    }
}

/// Reads bits from the end of the data to its start, the lowest of each byte first. A byte has
/// only 7 bits if these are ones and the byte before it was larger than 0x8F.
struct Backward<'a> {
    data: std::slice::Iter<'a, u8>,
    buffer: u64,
    count: u32,
    is_after_large: bool,
}

impl Backward<'_> {
    /// The next bits, up to 32, without going on.
    #[inline]
    fn peek(&mut self, count: u32) -> u32 {
        if self.count < count {
            while self.count <= 56 {
                let byte = self.data.next_back().copied().unwrap_or(0);
                let is_short = self.is_after_large && byte & 0x7F == 0x7F;
                let bits = if is_short { byte & 0x7F } else { byte };
                self.buffer |= (bits as u64) << self.count;
                self.count += 8 - is_short as u32;
                self.is_after_large = byte > 0x8F;
            }
        }
        (self.buffer & ((1 << count) - 1)) as u32
    }

    #[inline]
    fn read(&mut self, count: u32) -> u32 {
        let value = self.peek(count);
        self.skip(count);
        value
    }

    /// Goes on after `peek`.
    #[inline]
    fn skip(&mut self, count: u32) {
        self.buffer >>= count;
        self.count -= count;
    }
}

/// Reads events that are mostly the same, as runs.
struct Events<'a> {
    data: &'a [u8],
    /// The last byte shares its lower half with other data. All bits there count as ones.
    byte: u8,
    left: u32,
    state: usize,
    run: u32,
    ends_with_one: bool,
}

impl Events<'_> {
    fn bit(&mut self) -> u32 {
        if self.left == 0 {
            self.left = if self.byte == 0xFF { 7 } else { 8 };
            self.byte = match self.data {
                [] => 0xFF,
                [last] => last | 15,
                [first, ..] => *first,
            };
            self.data = self.data.get(1..).unwrap_or_default();
        }
        self.left -= 1;
        self.byte as u32 >> self.left & 1
    }

    fn next(&mut self) -> bool {
        const LENGTHS: [u32; 13] = [0, 0, 0, 1, 1, 1, 2, 2, 2, 3, 3, 4, 5];
        if self.run == 0 && !self.ends_with_one {
            let length = LENGTHS[self.state];
            if self.bit() == 1 {
                self.run = 1 << length;
                self.state = (self.state + 1).min(12);
            } else {
                self.run = (0..length).fold(0, |run, _| run << 1 | self.bit());
                self.ends_with_one = true;
                self.state = self.state.saturating_sub(1);
            }
        }
        if self.run > 0 {
            self.run -= 1;
            false
        } else {
            self.ends_with_one = false;
            true
        }
    }
}

/// How many more bits two quads need, for those that have such a number.
fn read_extra(codes: &mut Backward, has: [bool; 2], is_first_row: bool, both: bool) -> [u32; 2] {
    // The smallest number, and the count of bits to add.
    let mut parts = [(0, 0); 2];
    for i in 0..2 {
        if !has[i] {
            continue;
        }
        if i == 1 && is_first_row && has[0] && !both && parts[0].0 > 2 {
            // Both are not large, so if the first one is, there is only one bit.
            parts[1] = (1 + codes.read(1), 0);
            continue;
        }
        let bits = codes.peek(3);
        let (length, part) = match bits {
            _ if bits & 1 == 1 => (1, (1, 0)),
            _ if bits & 2 == 2 => (2, (2, 0)),
            4 => (3, (3, 1)),
            _ => (3, (5, 5)),
        };
        codes.skip(length);
        parts[i] = part;
    }
    parts.map(|(low, bits)| low + codes.read(bits) + if both { 2 } else { 0 })
}

impl BlockDecoder {
    /// Decodes a block. `planes` tells which plane the first pass goes down to, and `empty` how
    /// many are above it. The first pass and the others have data of their own.
    pub fn decode_fast(
        &mut self,
        (width, height): (usize, usize),
        (planes, empty): (u32, u32),
        passes: u32,
        (first, others): (&[u8], &[u8]),
        has_separate_stripes: bool,
    ) -> Result<(), DecodeError> {
        self.start(width, height);
        self.read_first(planes, empty, first)?;
        if planes < 2 || others.is_empty() {
            return Ok(());
        }
        if passes > 1 {
            self.find_fast(planes - 2, others, has_separate_stripes);
        }
        if passes > 2 {
            self.refine_fast(planes - 2, others);
        }
        Ok(())
    }

    /// The first pass, which goes through the block in quads of 2x2.
    fn read_first(&mut self, planes: u32, empty: u32, data: &[u8]) -> Result<(), DecodeError> {
        let [.., low, high] = *data else { return Err(DAMAGED) };
        let length = (high as usize) << 4 | low as usize & 15;
        if length < 2 || length > data.len() || length > 4079 {
            return Err(DAMAGED);
        }
        let (bits, rest) = data.split_at(data.len() - length);
        let mut bits = Forward::new(bits, 0xFF);
        let mut events = Events {
            data: &rest[..length - 1],
            byte: 0,
            left: 0,
            state: 0,
            run: 0,
            ends_with_one: false,
        };
        // The first byte has only its upper half here.
        let mut codes = Backward {
            data: rest[..length - 2].iter(),
            buffer: (low >> 4) as u64,
            count: if low >> 4 & 7 == 7 { 3 } else { 4 },
            is_after_large: low > 0x8F,
        };
        codes.buffer &= (1 << codes.count) - 1;

        let (width, height) = (self.width, self.height);
        let columns = width.div_ceil(2);
        // For the row above, the entries of the quads, and the numbers of the lower
        // coefficients. Both have a border.
        let mut above = vec![0u16; columns + 4];
        let mut entries = vec![0u16; columns + 4];
        let mut above_numbers = vec![0u64; 2 * columns + 4];
        let mut numbers = above_numbers.clone();
        for y in (0..height).step_by(2) {
            let table = &CODES[(y > 0) as usize];
            entries.fill(0);
            for pair in (0..columns).step_by(2) {
                let mut has_extra = [false; 2];
                for (i, has_extra) in has_extra.iter_mut().enumerate().take(columns - pair) {
                    let quad = pair + i;
                    // Quads count from 1 in both rows.
                    let left = entries[quad];
                    let context = if y == 0 {
                        (left & 0x10) << 3 | (left & 0xE0) << 2
                    } else {
                        let (near, next) = (above[quad + 1], above[quad + 2]);
                        (left & 0x40) << 2
                            | (left & 0x80) << 1
                            | above[quad] & 0x80
                            | (near & 0xA0) << 2
                            | (next & 0x20) << 4
                    };
                    if context == 0 && !events.next() {
                        continue;
                    }
                    let entry = table[context as usize | codes.peek(7) as usize];
                    codes.skip(entry as u32 & 7);
                    entries[quad + 1] = entry;
                    *has_extra = entry & 8 != 0;
                }
                let both = y == 0 && has_extra == [true; 2] && events.next();
                let extra = read_extra(&mut codes, has_extra, y == 0, both);

                for (i, extra) in extra.into_iter().enumerate().take(columns - pair) {
                    let quad = pair + i;
                    let entry = entries[quad + 1];
                    let x = 2 * quad;
                    // With more than one coefficient, the ones above tell how large they are.
                    let mut length = extra + 1;
                    if (entry >> 4 & 15).count_ones() > 1 && y > 0 {
                        let near = &above_numbers[x..][..4];
                        let all = near[0] | near[1] | near[2] | near[3];
                        length = extra + (all | 2).ilog2();
                    }
                    if length > empty + 2 {
                        return Err(DAMAGED);
                    }
                    for i in 0..4 {
                        let (x, y) = (x + i / 2, y + i % 2);
                        let number = if entry >> (4 + i) & 1 == 1 && x < width {
                            let length = length - (entry as u32 >> (12 + i) & 1);
                            let number = bits.read(length);
                            let is_negative = number & 1 == 1;
                            // The highest bit can be known, and the lowest is the sign. Half a
                            // step takes its place.
                            let number = number | (entry as u64 >> (8 + i) & 1) << length | 1;
                            if y < height {
                                self.values[y * width + x] = (number + 2) << (planes - 1);
                                self.flags[(y + 1) * (width + 2) + x + 1] =
                                    FOUND | if is_negative { NEGATIVE } else { 0 };
                            }
                            number
                        } else {
                            0
                        };
                        if i % 2 == 1 {
                            numbers[x + 1] = number;
                        }
                    }
                }
            }
            std::mem::swap(&mut entries, &mut above);
            std::mem::swap(&mut numbers, &mut above_numbers);
        }
        Ok(())
    }

    /// The second pass: coefficients that have one beside them that is not zero.
    fn find_fast(&mut self, plane: u32, data: &[u8], has_separate_stripes: bool) {
        let mut bits = Forward::new(data, 0);
        let stride = self.width + 2;
        let mut found = Vec::with_capacity(16);
        for top in (0..self.height).step_by(4) {
            let bottom = (top + 4).min(self.height);
            // The signs come after each 4 columns.
            for left in (0..self.width).step_by(4) {
                for x in left..(left + 4).min(self.width) {
                    for y in top..bottom {
                        let at = (y + 1) * stride + x + 1;
                        if self.flags[at] != 0 {
                            continue;
                        }
                        let row =
                            |at: usize| self.flags[at - 1] | self.flags[at] | self.flags[at + 1];
                        let mut near = row(at - stride) | row(at);
                        if y % 4 < 3 || !has_separate_stripes {
                            near |= row(at + stride);
                        }
                        if near != 0 && bits.read(1) == 1 {
                            self.flags[at] = DONE;
                            self.values[y * self.width + x] = 3 << plane;
                            found.push(at);
                        }
                    }
                }
                for at in found.drain(..) {
                    if bits.read(1) == 1 {
                        self.flags[at] |= NEGATIVE;
                    }
                }
            }
        }
    }

    /// The third pass: one more bit for the coefficients of the first pass.
    fn refine_fast(&mut self, plane: u32, data: &[u8]) {
        let mut bits = Backward { data: data.iter(), buffer: 0, count: 0, is_after_large: true };
        for top in (0..self.height).step_by(4) {
            for x in 0..self.width {
                for y in top..(top + 4).min(self.height) {
                    if self.flags[(y + 1) * (self.width + 2) + x + 1] & FOUND != 0 {
                        let value = &mut self.values[y * self.width + x];
                        // The half step becomes this bit, and a new one goes below it.
                        *value = *value & !(2 << plane)
                            | (bits.read(1) as u64) << (plane + 1)
                            | 1 << plane;
                    }
                }
            }
        }
    }
}
