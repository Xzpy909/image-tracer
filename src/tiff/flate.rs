//! zlib (RFC 1950) and DEFLATE (RFC 1951) decompression.

/// The longest code, in bits.
const MAX_BITS: usize = 15;

/// Lengths of matches: the smallest for each symbol from 257 on, and the number
/// of extra bits.
const LENGTHS: [(u16, u8); 29] = [
    (3, 0),
    (4, 0),
    (5, 0),
    (6, 0),
    (7, 0),
    (8, 0),
    (9, 0),
    (10, 0),
    (11, 1),
    (13, 1),
    (15, 1),
    (17, 1),
    (19, 2),
    (23, 2),
    (27, 2),
    (31, 2),
    (35, 3),
    (43, 3),
    (51, 3),
    (59, 3),
    (67, 4),
    (83, 4),
    (99, 4),
    (115, 4),
    (131, 5),
    (163, 5),
    (195, 5),
    (227, 5),
    (258, 0),
];

/// The order in which the lengths of the code length codes are stored.
const CODE_LENGTH_ORDER: [usize; 19] =
    [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];

/// Decompresses zlib data, up to `limit` bytes. If it is damaged, the result is what comes
/// before the damage. The checksum does not count, because a wrong one hurts nobody.
pub(crate) fn decode(data: &[u8], limit: usize) -> Vec<u8> {
    let mut out = Vec::new();
    let has_header = data.first_chunk().is_some_and(|&[method, flags]| {
        method & 15 == 8 && u16::from_be_bytes([method, flags]) % 31 == 0
    });
    if has_header {
        let mut bits = Bits { data: &data[2..], buffer: 0, count: 0 };
        // There is nothing to tell about the end, as the caller knows how much to expect.
        let _ = blocks(&mut bits, &mut out, limit);
        out.truncate(limit);
    }
    out
}

/// The data is damaged, or there is enough of it.
struct Stop;

type Result<T> = std::result::Result<T, Stop>;

fn check_size(size: usize, limit: usize) -> Result<()> {
    if size < limit {
        Ok(())
    } else {
        Err(Stop)
    }
}

/// Reads bits, the lowest of each byte first.
struct Bits<'a> {
    data: &'a [u8],
    buffer: u64,
    count: u32,
}

impl Bits<'_> {
    /// Fills the buffer to at least 56 bits, or with all bits that are left.
    fn refill(&mut self) {
        while self.count <= 56 {
            let Some((&byte, rest)) = self.data.split_first() else {
                return;
            };
            self.data = rest;
            self.buffer |= u64::from(byte) << self.count;
            self.count += 8;
        }
    }

    fn skip(&mut self, count: u32) -> Result<()> {
        self.count = self.count.checked_sub(count).ok_or(Stop)?;
        self.buffer >>= count;
        Ok(())
    }

    /// Takes up to 16 bits.
    fn take(&mut self, count: u32) -> Result<u32> {
        if self.count < count {
            self.refill();
        }
        let value = self.buffer as u32 & ((1 << count) - 1);
        self.skip(count)?;
        Ok(value)
    }
}

/// Codes up to this length are looked up at once.
const FAST_BITS: u32 = 10;

/// A Huffman code: how many codes there are of each length, and the symbols in
/// the order of their codes.
struct Code {
    /// For the next `FAST_BITS` bits, the symbol times 16 plus the length of
    /// its code, or 0 if the code is longer.
    fast: Vec<u16>,
    counts: [u16; MAX_BITS + 1],
    symbols: Vec<u16>,
}

impl Code {
    fn new(lengths: &[u8]) -> Result<Code> {
        let mut counts = [0; MAX_BITS + 1];
        for &length in lengths {
            counts[usize::from(length)] += 1;
        }
        counts[0] = 0;
        let mut left = 1;
        let mut starts = [0; MAX_BITS + 2];
        for length in 1..=MAX_BITS {
            left = 2 * left - i32::from(counts[length]);
            if left < 0 {
                return Err(Stop);
            }
            starts[length + 1] = starts[length] + usize::from(counts[length]);
        }
        let mut symbols = vec![0; starts[MAX_BITS + 1]];
        for (symbol, &length) in lengths.iter().enumerate() {
            if length != 0 {
                let place = &mut starts[usize::from(length)];
                symbols[*place] = symbol as u16;
                *place += 1;
            }
        }
        let mut fast = vec![0; 1 << FAST_BITS];
        let mut index = 0;
        let mut code = 0u32;
        for length in 1..=FAST_BITS {
            for _ in 0..counts[length as usize] {
                // The first bit of a code is the lowest one in the data.
                let first = code.reverse_bits() >> (32 - length);
                for place in (first as usize..fast.len()).step_by(1 << length) {
                    fast[place] = symbols[index] << 4 | length as u16;
                }
                index += 1;
                code += 1;
            }
            code <<= 1;
        }
        Ok(Code { fast, counts, symbols })
    }

    fn decode(&self, bits: &mut Bits) -> Result<usize> {
        if bits.count < MAX_BITS as u32 {
            bits.refill();
        }
        let entry = self.fast[bits.buffer as usize & ((1 << FAST_BITS) - 1)];
        if entry != 0 {
            bits.skip(u32::from(entry) & 15)?;
            return Ok(usize::from(entry >> 4));
        }
        let mut code = 0;
        let mut first = 0;
        let mut index = 0;
        for &count in &self.counts[1..] {
            let count = usize::from(count);
            code |= bits.take(1)? as usize;
            if code < first + count {
                return Ok(self.symbols[index + code - first].into());
            }
            index += count;
            first = (first + count) << 1;
            code <<= 1;
        }
        Err(Stop)
    }
}

fn blocks(bits: &mut Bits, out: &mut Vec<u8>, limit: usize) -> Result<()> {
    loop {
        let is_last = bits.take(1)? == 1;
        match bits.take(2)? {
            0 => stored(bits, out, limit)?,
            1 => {
                let mut lengths = [8; 288];
                lengths[144..256].fill(9);
                lengths[256..280].fill(7);
                let distances = Code::new(&[5; 30])?;
                compressed(bits, out, limit, &Code::new(&lengths)?, &distances)?;
            }
            2 => {
                let (literals, distances) = dynamic_codes(bits)?;
                compressed(bits, out, limit, &literals, &distances)?;
            }
            _ => return Err(Stop),
        }
        if is_last {
            return Ok(());
        }
    }
}

fn stored(bits: &mut Bits, out: &mut Vec<u8>, limit: usize) -> Result<()> {
    bits.take(bits.count % 8)?;
    let size = bits.take(16)?;
    if bits.take(16)? != size ^ 0xffff {
        return Err(Stop);
    }
    // Whole bytes may be left in the buffer.
    let mut size = size as usize;
    while size > 0 && bits.count > 0 {
        out.push(bits.take(8)? as u8);
        check_size(out.len(), limit)?;
        size -= 1;
    }
    let (part, rest) = bits.data.split_at(size.min(bits.data.len()));
    out.extend_from_slice(part);
    check_size(out.len(), limit)?;
    bits.data = rest;
    if part.len() == size {
        Ok(())
    } else {
        Err(Stop)
    }
}

/// Reads the codes for literals and lengths, and for distances.
fn dynamic_codes(bits: &mut Bits) -> Result<(Code, Code)> {
    let literal_count = bits.take(5)? as usize + 257;
    let distance_count = bits.take(5)? as usize + 1;
    let length_count = bits.take(4)? as usize + 4;
    if literal_count > 286 || distance_count > 30 {
        return Err(Stop);
    }
    let mut code_lengths = [0; 19];
    for &place in &CODE_LENGTH_ORDER[..length_count] {
        code_lengths[place] = bits.take(3)? as u8;
    }
    let code = Code::new(&code_lengths)?;
    let total = literal_count + distance_count;
    let mut lengths = Vec::with_capacity(total);
    while lengths.len() < total {
        let (length, count) = match code.decode(bits)? {
            16 => {
                let &last = lengths.last().ok_or(Stop)?;
                (last, 3 + bits.take(2)?)
            }
            17 => (0, 3 + bits.take(3)?),
            18 => (0, 11 + bits.take(7)?),
            length => (length as u8, 1),
        };
        lengths.extend((0..count).map(|_| length));
    }
    if lengths.len() > total {
        return Err(Stop);
    }
    let (literals, distances) = lengths.split_at(literal_count);
    Ok((Code::new(literals)?, Code::new(distances)?))
}

fn compressed(
    bits: &mut Bits,
    out: &mut Vec<u8>,
    limit: usize,
    literals: &Code,
    distances: &Code,
) -> Result<()> {
    const END: usize = 256;
    loop {
        let symbol = literals.decode(bits)?;
        if symbol < END {
            out.push(symbol as u8);
            check_size(out.len(), limit)?;
            continue;
        }
        if symbol == END {
            return Ok(());
        }
        let &(length, extra) = LENGTHS.get(symbol - END - 1).ok_or(Stop)?;
        let length = usize::from(length) + bits.take(extra.into())? as usize;
        // Distances have two symbols for each number of extra bits.
        let symbol = distances.decode(bits)? as u32;
        let distance = match symbol {
            0..4 => symbol + 1,
            _ => {
                let extra = symbol / 2 - 1;
                ((2 + symbol % 2) << extra) + 1 + bits.take(extra)?
            }
        };
        let start = out.len().checked_sub(distance as usize).ok_or(Stop)?;
        if start + length <= out.len() {
            out.extend_from_within(start..start + length);
        } else {
            // The part to repeat overlaps with the result.
            for at in start..start + length {
                out.push(out[at]);
            }
        }
        check_size(out.len(), limit)?;
    }
}
