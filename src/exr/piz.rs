//! PIZ compression: a wavelet, and then a Huffman code.

use super::header::Reader;
use crate::DecodeError;

/// Numbers up to 65535, and one that stands for a run.
const SYMBOLS: usize = 65537;
const LONGEST_CODE: usize = 58;
/// The codes up to this length are found at once.
const FAST_BITS: u32 = 12;

/// The size of a channel in a chunk, counted in numbers of 16 bits.
pub struct Plane {
    pub width: usize,
    pub height: usize,
    /// 2 for samples of 32 bits.
    pub numbers: usize,
}

/// Returns the numbers of all channels, one channel after the other.
pub fn decode(data: &[u8], planes: &[Plane]) -> Result<Vec<u16>, DecodeError> {
    let count = planes.iter().map(|p| p.width * p.height * p.numbers).sum();
    let mut data = Reader(data);

    // Which numbers there are, as one bit for each. Only the bytes that are not zero are stored.
    let [a, b, c, d] = data.array()?;
    let (first, last) = (u16::from_le_bytes([a, b]) as usize, u16::from_le_bytes([c, d]) as usize);
    let mut bitmap = [0; 8192];
    if last >= bitmap.len() {
        return Err(DecodeError::Invalid("table of a PIZ chunk"));
    }
    if first <= last {
        bitmap[first..=last].copy_from_slice(data.take(last - first + 1)?);
    }
    let is_used = |i: &u16| *i == 0 || bitmap[*i as usize / 8] >> (i % 8) & 1 == 1;
    let table: Vec<u16> = (0..=u16::MAX).filter(is_used).collect();

    let length = data.u32()? as usize;
    let mut out = read_codes(data.take(length)?, count)?;
    let mut rest = &mut out[..];
    let is_small = table.len() <= 1 << 14;
    for plane in planes {
        let (numbers, after) = rest.split_at_mut(plane.width * plane.height * plane.numbers);
        for first in 0..plane.numbers {
            if is_small {
                synthesize(numbers, first, plane, combine_small);
            } else {
                synthesize(numbers, first, plane, combine);
            }
        }
        rest = after;
    }
    // Numbers that are not in the table only come from damage.
    out.iter_mut().for_each(|number| *number = table.get(*number as usize).copied().unwrap_or(0));
    Ok(out)
}

/// Reads bits, starting with the highest. After the end, there are zeros.
struct Bits<'a> {
    data: std::slice::Iter<'a, u8>,
    buffer: u64,
    count: u32,
    /// How many bits were read that do not exist.
    missing: u32,
}

impl<'a> Bits<'a> {
    fn new(data: &'a [u8]) -> Self {
        Bits { data: data.iter(), buffer: 0, count: 0, missing: 0 }
    }

    /// The next bits, up to 32, without going on.
    fn peek(&mut self, count: u32) -> u32 {
        while self.count < count {
            let byte = self.data.next().copied().unwrap_or_else(|| {
                self.missing += 8;
                0
            });
            self.buffer = self.buffer << 8 | byte as u64;
            self.count += 8;
        }
        (self.buffer >> (self.count - count)) as u32 & ((1u64 << count) - 1) as u32
    }

    fn read(&mut self, count: u32) -> u32 {
        let value = self.peek(count);
        self.count -= count;
        value
    }

    fn is_over(&self) -> bool {
        self.missing > self.count
    }
}

/// Reads numbers with a Huffman code. DWAA and DWAB have it too.
pub fn read_codes(data: &[u8], count: usize) -> Result<Vec<u16>, DecodeError> {
    let error = DecodeError::Invalid("code of a PIZ chunk");
    let mut data = Reader(data);
    let (first, last) = (data.u32()? as usize, data.u32()? as usize);
    data.take(12)?;
    if first >= SYMBOLS || last >= SYMBOLS || first > last {
        return Err(error);
    }

    // The length of the code of each symbol, with short forms for symbols without any.
    let mut lengths = vec![0u8; SYMBOLS];
    let mut bits = Bits::new(data.0);
    let mut symbol = first;
    while symbol <= last {
        symbol += match bits.read(6) as usize {
            63 => bits.read(8) as usize + 6,
            length @ 59.. => length - 59 + 2,
            length => {
                lengths[symbol] = length as u8;
                1
            }
        };
        if bits.is_over() {
            return Err(DecodeError::Truncated);
        }
    }
    if symbol > last + 1 {
        return Err(error);
    }

    // Longer codes have smaller numbers. Those of the same length are in the order of the symbols.
    let mut counts = [0u64; LONGEST_CODE + 1];
    lengths.iter().filter(|&&length| length > 0).for_each(|&length| counts[length as usize] += 1);
    let mut starts = [0u64; LONGEST_CODE + 2];
    for length in (1..=LONGEST_CODE).rev() {
        let code = starts[length] + counts[length];
        starts[length - 1] = code.div_ceil(2);
        if code % 2 == 1 && length > 1 || code > 1 << length {
            return Err(error);
        }
    }
    let mut offsets = [0; LONGEST_CODE + 2];
    for length in 1..=LONGEST_CODE {
        offsets[length + 1] = offsets[length] + counts[length] as usize;
    }
    let mut symbols = vec![0u32; offsets[LONGEST_CODE + 1]];
    let mut next = offsets;
    for (symbol, &length) in lengths.iter().enumerate().filter(|(_, &length)| length > 0) {
        symbols[next[length as usize]] = symbol as u32;
        next[length as usize] += 1;
    }
    let find = |code: u64, length: usize| {
        let index = code.checked_sub(starts[length]).filter(|&index| index < counts[length])?;
        Some(symbols[offsets[length] + index as usize])
    };
    // For the next bits, the symbol and the length of its code.
    let fast: Vec<(u32, u8)> = (0..1u64 << FAST_BITS)
        .map(|next| {
            let find = |length: u32| {
                let symbol = find(next >> (FAST_BITS - length), length as usize)?;
                Some((symbol, length as u8))
            };
            (1..=FAST_BITS).find_map(find).unwrap_or((0, 0))
        })
        .collect();

    // The codes start at a whole byte.
    let used = data.0.len() - bits.data.len() - bits.count as usize / 8;
    let mut bits = Bits::new(&data.0[used..]);
    let mut out: Vec<u16> = Vec::with_capacity(count);
    while out.len() < count {
        let (mut symbol, length) = fast[bits.peek(FAST_BITS) as usize];
        if length > 0 {
            bits.read(length as u32);
        } else {
            let mut code = bits.read(FAST_BITS) as u64;
            let mut length = FAST_BITS as usize;
            symbol = loop {
                length += 1;
                if length > LONGEST_CODE {
                    return Err(error);
                }
                code = code << 1 | bits.read(1) as u64;
                if let Some(symbol) = find(code, length) {
                    break symbol;
                }
            };
        }
        if symbol as usize == last {
            // The number before it, some more times.
            let more = bits.read(8) as usize;
            let number = *out.last().ok_or(error.clone())?;
            if more > count - out.len() {
                return Err(error);
            }
            out.resize(out.len() + more, number);
        } else {
            out.push(symbol as u16);
        }
        if bits.is_over() {
            return Err(DecodeError::Truncated);
        }
    }
    Ok(out)
}

/// Gets two numbers from their average and their difference. For numbers with 14 bits.
fn combine_small(low: u16, high: u16) -> (u16, u16) {
    let (low, high) = (low as i16 as i32, high as i16 as i32);
    let first = low + (high & 1) + (high >> 1);
    (first as u16, (first - high) as u16)
}

/// The same for all numbers.
fn combine(low: u16, high: u16) -> (u16, u16) {
    let second = low.wrapping_sub(high >> 1);
    (high.wrapping_add(second).wrapping_sub(0x8000), second)
}

/// Reverts the wavelet for every number after `first` that belongs to the same half of a sample.
fn synthesize(
    data: &mut [u16],
    first: usize,
    plane: &Plane,
    combine: impl Fn(u16, u16) -> (u16, u16),
) {
    let (width, height, step) = (plane.width, plane.height, plane.numbers);
    let mut pair = |a: usize, b: usize| (data[a], data[b]) = combine(data[a], data[b]);
    let smaller = width.min(height);
    if smaller == 0 {
        return;
    }
    let mut size = 1 << smaller.ilog2();
    while size > 1 {
        let half = size / 2;
        let at = |x: usize, y: usize| first + (y * width + x) * step;
        // Whether half a square is left over at the right or at the bottom.
        let (has_column, has_row) = (width & half != 0, height & half != 0);
        let (columns, rows) = (width / size * size, height / size * size);
        for y in (0..rows).step_by(size) {
            for x in (0..columns).step_by(size) {
                pair(at(x, y), at(x, y + half));
                pair(at(x + half, y), at(x + half, y + half));
                pair(at(x, y), at(x + half, y));
                pair(at(x, y + half), at(x + half, y + half));
            }
            if has_column {
                pair(at(columns, y), at(columns, y + half));
            }
        }
        if has_row {
            for x in (0..columns).step_by(size) {
                pair(at(x, rows), at(x + half, rows));
            }
        }
        size = half;
    }
}
