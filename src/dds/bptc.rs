//! BC6H and BC7, which divide a block into up to three parts with colors of their own.

use super::blocks::Block;
use crate::float::half;
use std::sync::OnceLock;

/// Which of two parts each pixel belongs to, as one bit for each, starting with the lowest.
const TWO_PARTS: [u16; 64] = [
    0xCCCC, 0x8888, 0xEEEE, 0xECC8, 0xC880, 0xFEEC, 0xFEC8, 0xEC80, 0xC800, 0xFFEC, 0xFE80, 0xE800,
    0xFFE8, 0xFF00, 0xFFF0, 0xF000, 0xF710, 0x008E, 0x7100, 0x08CE, 0x008C, 0x7310, 0x3100, 0x8CCE,
    0x088C, 0x3110, 0x6666, 0x366C, 0x17E8, 0x0FF0, 0x718E, 0x399C, 0xAAAA, 0xF0F0, 0x5A5A, 0x33CC,
    0x3C3C, 0x55AA, 0x9696, 0xA55A, 0x73CE, 0x13C8, 0x324C, 0x3BDC, 0x6996, 0xC33C, 0x9966, 0x0660,
    0x0272, 0x04E4, 0x4E40, 0x2720, 0xC936, 0x936C, 0x39C6, 0x639C, 0x9336, 0x9CC6, 0x817E, 0xE718,
    0xCCF0, 0x0FCC, 0x7744, 0xEE22,
];

/// Which of three parts each pixel belongs to, as two bits for each.
const THREE_PARTS: [u32; 64] = [
    0xAA685050, 0x6A5A5040, 0x5A5A4200, 0x5450A0A8, 0xA5A50000, 0xA0A05050, 0x5555A0A0, 0x5A5A5050,
    0xAA550000, 0xAA555500, 0xAAAA5500, 0x90909090, 0x94949494, 0xA4A4A4A4, 0xA9A59450, 0x2A0A4250,
    0xA5945040, 0x0A425054, 0xA5A5A500, 0x55A0A0A0, 0xA8A85454, 0x6A6A4040, 0xA4A45000, 0x1A1A0500,
    0x0050A4A4, 0xAAA59090, 0x14696914, 0x69691400, 0xA08585A0, 0xAA821414, 0x50A4A450, 0x6A5A0200,
    0xA9A58000, 0x5090A0A8, 0xA8A09050, 0x24242424, 0x00AA5500, 0x24924924, 0x24499224, 0x50A50A50,
    0x500AA550, 0xAAAA4444, 0x66660000, 0xA5A0A5A0, 0x50A050A0, 0x69286928, 0x44AAAA44, 0x66666600,
    0xAA444444, 0x54A854A8, 0x95809580, 0x96969600, 0xA85454A8, 0x80959580, 0xAA141414, 0x96960000,
    0xAAAA1414, 0xA05050A0, 0xA0A5A5A0, 0x96000000, 0x40804080, 0xA9A8A9A8, 0xAAAAAA44, 0x2A4A5254,
];

/// The pixel of the second of two parts whose index has one bit less.
const SHORT_OF_TWO: [u8; 64] = [
    15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 2, 8, 2, 2, 8, 8, 15, 2, 8,
    2, 2, 8, 8, 2, 2, 15, 15, 6, 8, 2, 8, 15, 15, 2, 8, 2, 2, 2, 15, 15, 6, 6, 2, 6, 8, 15, 15, 2,
    2, 15, 15, 15, 15, 15, 2, 2, 15,
];

/// The same for the second and the third of three parts.
const SHORT_OF_THREE: [[u8; 64]; 2] = [
    [
        3, 3, 15, 15, 8, 3, 15, 15, 8, 8, 6, 6, 6, 5, 3, 3, 3, 3, 8, 15, 3, 3, 6, 10, 5, 8, 8, 6,
        8, 5, 15, 15, 8, 15, 3, 5, 6, 10, 8, 15, 15, 3, 15, 5, 15, 15, 15, 15, 3, 15, 5, 5, 5, 8,
        5, 10, 5, 10, 8, 13, 15, 12, 3, 3,
    ],
    [
        15, 8, 8, 3, 15, 15, 3, 8, 15, 15, 15, 15, 15, 15, 15, 8, 15, 8, 15, 3, 15, 8, 15, 8, 3,
        15, 6, 10, 15, 15, 10, 8, 15, 3, 15, 10, 10, 8, 9, 10, 6, 15, 8, 15, 3, 6, 6, 8, 15, 3, 15,
        15, 15, 15, 15, 15, 15, 15, 15, 15, 3, 15, 15, 8,
    ],
];

/// How much of the second color an index means, of 64.
fn weight(index: u32, bits: u32) -> u32 {
    const TWO: [u8; 4] = [0, 21, 43, 64];
    const THREE: [u8; 8] = [0, 9, 18, 27, 37, 46, 55, 64];
    const FOUR: [u8; 16] = [0, 4, 9, 13, 17, 21, 26, 30, 34, 38, 43, 47, 51, 55, 60, 64];
    match bits {
        2 => TWO[index as usize] as u32,
        3 => THREE[index as usize] as u32,
        _ => FOUR[index as usize] as u32,
    }
}

/// Reads bits, starting with the lowest.
struct Bits(u128);

impl Bits {
    fn read(&mut self, count: u32) -> u32 {
        let value = self.0 as u32 & ((1u64 << count) - 1) as u32;
        self.0 >>= count;
        value
    }

    /// Reads the indices of all pixels. The first pixel of each part has one bit less.
    fn indices(&mut self, bits: u32, is_short: impl Fn(usize) -> bool) -> [u32; 16] {
        std::array::from_fn(|i| self.read(bits - is_short(i) as u32))
    }
}

/// The part that a pixel belongs to, if there are so many.
fn part(parts: u32, shape: usize, pixel: usize) -> usize {
    match parts {
        1 => 0,
        2 => (TWO_PARTS[shape] >> pixel & 1) as usize,
        _ => (THREE_PARTS[shape] >> (2 * pixel) & 3) as usize,
    }
}

fn is_short(parts: u32, shape: usize, pixel: usize) -> bool {
    pixel == 0
        || match parts {
            1 => false,
            2 => SHORT_OF_TWO[shape] as usize == pixel,
            _ => SHORT_OF_THREE.iter().any(|table| table[shape] as usize == pixel),
        }
}

/// The parts of a BC7 block in one of its modes. All but `parts` are numbers of bits.
struct Mode {
    parts: u32,
    shape: u32,
    /// Which color changes its place with alpha.
    rotation: u32,
    /// Whether colors and alpha exchange their indices.
    selection: u32,
    color: u32,
    alpha: u32,
    /// One more bit for each color, or for both colors of a part.
    own_last_bit: bool,
    shared_last_bit: bool,
    index: u32,
    second_index: u32,
}

#[rustfmt::skip]
const MODES: [Mode; 8] = {
    const fn mode(
        [parts, shape, rotation, selection, color, alpha, own, shared, index, second_index]: [u32; 10],
    ) -> Mode {
        let (own_last_bit, shared_last_bit) = (own == 1, shared == 1);
        Mode {
            parts, shape, rotation, selection, color, alpha, own_last_bit, shared_last_bit, index,
            second_index,
        }
    }
    [
        mode([3, 4, 0, 0, 4, 0, 1, 0, 3, 0]),
        mode([2, 6, 0, 0, 6, 0, 0, 1, 3, 0]),
        mode([3, 6, 0, 0, 5, 0, 0, 0, 2, 0]),
        mode([2, 6, 0, 0, 7, 0, 1, 0, 2, 0]),
        mode([1, 0, 2, 1, 5, 6, 0, 0, 2, 3]),
        mode([1, 0, 2, 0, 7, 8, 0, 0, 2, 2]),
        mode([1, 0, 0, 0, 7, 7, 1, 0, 4, 0]),
        mode([2, 6, 0, 0, 5, 5, 1, 0, 2, 0]),
    ]
};

/// BC7. Blocks without a valid mode are transparent.
pub fn bc7(data: &[u8; 16]) -> Block<[u8; 4]> {
    let Some(mode) = MODES.get(data[0].trailing_zeros() as usize) else { return [[0; 4]; 16] };
    let mut bits = Bits(u128::from_le_bytes(*data) >> (data[0].trailing_zeros() + 1));
    let shape = bits.read(mode.shape) as usize;
    let rotation = bits.read(mode.rotation);
    let is_exchanged = bits.read(mode.selection) == 1;

    let ends = mode.parts as usize * 2;
    let mut colors = [[0u32; 4]; 6];
    for channel in 0..4 {
        let count = if channel < 3 { mode.color } else { mode.alpha };
        colors[..ends].iter_mut().for_each(|color| color[channel] = bits.read(count));
    }
    let mut last_bits = [0; 6];
    if mode.own_last_bit {
        last_bits[..ends].iter_mut().for_each(|bit| *bit = bits.read(1));
    } else if mode.shared_last_bit {
        last_bits[..ends].chunks_mut(2).for_each(|pair| pair.fill(bits.read(1)));
    }
    let more = (mode.own_last_bit || mode.shared_last_bit) as u32;
    for (color, last) in colors[..ends].iter_mut().zip(last_bits) {
        for (channel, value) in color.iter_mut().enumerate() {
            let count = if channel < 3 { mode.color } else { mode.alpha };
            if count == 0 {
                *value = 255;
                continue;
            }
            // Up to 8 bits, where the lowest ones are the highest again.
            let (value_with_last, count) = (*value << more | last & more, count + more);
            let high = value_with_last << (8 - count);
            *value = high | high >> count;
        }
    }

    let first = bits.indices(mode.index, |i| is_short(mode.parts, shape, i));
    let (mut color, mut alpha) = ((first, mode.index), (first, mode.index));
    if mode.second_index > 0 {
        alpha = (bits.indices(mode.second_index, |i| i == 0), mode.second_index);
        if is_exchanged {
            (color, alpha) = (alpha, color);
        }
    }
    std::array::from_fn(|i| {
        let part = part(mode.parts, shape, i);
        let (a, b) = (colors[2 * part], colors[2 * part + 1]);
        let mut pixel = std::array::from_fn(|channel| {
            let (indices, bits) = if channel < 3 { color } else { alpha };
            let weight = weight(indices[i], bits);
            ((a[channel] * (64 - weight) + b[channel] * weight + 32) >> 6) as u8
        });
        if rotation > 0 {
            pixel.swap(rotation as usize - 1, 3);
        }
        pixel
    })
}

/// The bits of a BC6H block in one of its modes, in their order.
struct Layout {
    /// How the block starts, with 2 or 5 bits.
    mark: u32,
    /// Bits of the first color, and of the others in red, green and blue.
    bits: u32,
    others: [u32; 3],
    /// Color, channel, the lowest bit, how many bits, and whether the highest one comes first.
    fields: Vec<(usize, usize, u32, u32, bool)>,
}

/// The mark, the numbers of bits, and the fields. The names are those of the standard: red,
/// green or blue of the four colors w, x, y and z. `9-0` are the bits 0 to 9, and the one at
/// the right comes first.
const LAYOUTS: [(u32, [u32; 4], &str); 14] = [
    (
        0b00,
        [10, 5, 5, 5],
        "gy4 by4 bz4 rw9-0 gw9-0 bw9-0 rx4-0 gz4 gy3-0 gx4-0 bz0 gz3-0 bx4-0 bz1 by3-0 ry4-0 bz2 \
         rz4-0 bz3",
    ),
    (
        0b01,
        [7, 6, 6, 6],
        "gy5 gz4 gz5 rw6-0 bz0 bz1 by4 gw6-0 by5 bz2 gy4 bw6-0 bz3 bz5 bz4 rx5-0 gy3-0 gx5-0 gz3-0 \
         bx5-0 by3-0 ry5-0 rz5-0",
    ),
    (
        0b00010,
        [11, 5, 4, 4],
        "rw9-0 gw9-0 bw9-0 rx4-0 rw10 gy3-0 gx3-0 gw10 bz0 gz3-0 bx3-0 bw10 bz1 by3-0 ry4-0 bz2 \
         rz4-0 bz3",
    ),
    (
        0b00110,
        [11, 4, 5, 4],
        "rw9-0 gw9-0 bw9-0 rx3-0 rw10 gz4 gy3-0 gx4-0 gw10 gz3-0 bx3-0 bw10 bz1 by3-0 ry3-0 bz0 bz2 \
         rz3-0 gy4 bz3",
    ),
    (
        0b01010,
        [11, 4, 4, 5],
        "rw9-0 gw9-0 bw9-0 rx3-0 rw10 by4 gy3-0 gx3-0 gw10 bz0 gz3-0 bx4-0 bw10 by3-0 ry3-0 bz1 bz2 \
         rz3-0 bz4 bz3",
    ),
    (
        0b01110,
        [9, 5, 5, 5],
        "rw8-0 by4 gw8-0 gy4 bw8-0 bz4 rx4-0 gz4 gy3-0 gx4-0 bz0 gz3-0 bx4-0 bz1 by3-0 ry4-0 bz2 \
         rz4-0 bz3",
    ),
    (
        0b10010,
        [8, 6, 5, 5],
        "rw7-0 gz4 by4 gw7-0 bz2 gy4 bw7-0 bz3 bz4 rx5-0 gy3-0 gx4-0 bz0 gz3-0 bx4-0 bz1 by3-0 \
         ry5-0 rz5-0",
    ),
    (
        0b10110,
        [8, 5, 6, 5],
        "rw7-0 bz0 by4 gw7-0 gy5 gy4 bw7-0 gz5 bz4 rx4-0 gz4 gy3-0 gx5-0 gz3-0 bx4-0 bz1 by3-0 \
         ry4-0 bz2 rz4-0 bz3",
    ),
    (
        0b11010,
        [8, 5, 5, 6],
        "rw7-0 bz1 by4 gw7-0 by5 gy4 bw7-0 bz5 bz4 rx4-0 gz4 gy3-0 gx4-0 bz0 gz3-0 bx5-0 by3-0 \
         ry4-0 bz2 rz4-0 bz3",
    ),
    (
        0b11110,
        [6, 6, 6, 6],
        "rw5-0 gz4 bz0 bz1 by4 gw5-0 gy5 by5 bz2 gy4 bw5-0 gz5 bz3 bz5 bz4 rx5-0 gy3-0 gx5-0 gz3-0 \
         bx5-0 by3-0 ry5-0 rz5-0",
    ),
    (0b00011, [10, 10, 10, 10], "rw9-0 gw9-0 bw9-0 rx9-0 gx9-0 bx9-0"),
    (0b00111, [11, 9, 9, 9], "rw9-0 gw9-0 bw9-0 rx8-0 rw10 gx8-0 gw10 bx8-0 bw10"),
    (0b01011, [12, 8, 8, 8], "rw9-0 gw9-0 bw9-0 rx7-0 rw10-11 gx7-0 gw10-11 bx7-0 bw10-11"),
    (0b01111, [16, 4, 4, 4], "rw9-0 gw9-0 bw9-0 rx3-0 rw10-15 gx3-0 gw10-15 bx3-0 bw10-15"),
];

fn layouts() -> &'static [Layout] {
    static PARSED: OnceLock<Vec<Layout>> = OnceLock::new();
    PARSED.get_or_init(|| {
        let field = |name: &str| {
            let (names, numbers) = name.split_at(2);
            let find = |all: &str, at: usize| all.find(&names[at..=at]).expect("a known name");
            let (left, right) = numbers.split_once('-').unwrap_or((numbers, numbers));
            let [left, right] = [left, right].map(|n| n.parse::<u32>().expect("a number"));
            let count = left.abs_diff(right) + 1;
            (find("wxyz", 1), find("rgb", 0), left.min(right), count, left < right)
        };
        let layout = |&(mark, [bits, red, green, blue], fields): &(u32, [u32; 4], &str)| Layout {
            mark,
            bits,
            others: [red, green, blue],
            fields: fields.split_ascii_whitespace().map(field).collect(),
        };
        LAYOUTS.iter().map(layout).collect()
    })
}

/// BC6H: floating point with half precision. Blocks without a valid mode are black.
pub fn bc6h(data: &[u8; 16], is_signed: bool) -> Block<[f32; 3]> {
    let mut bits = Bits(u128::from_le_bytes(*data));
    let mark = if data[0] & 2 == 0 { bits.read(2) } else { bits.read(5) };
    let Some((number, layout)) = layouts().iter().enumerate().find(|(_, l)| l.mark == mark) else {
        return [[0.0; 3]; 16];
    };
    let mut colors = [[0i32; 3]; 4];
    for &(color, channel, low, count, is_reversed) in &layout.fields {
        let mut value = bits.read(count);
        if is_reversed {
            value = value.reverse_bits() >> (32 - count);
        }
        colors[color][channel] |= (value << low) as i32;
    }
    let parts = if number < 10 { 2 } else { 1 };
    let shape = if parts == 2 { bits.read(5) as usize } else { 0 };
    let index_bits = if parts == 2 { 3 } else { 4 };
    let indices = bits.indices(index_bits, |i| is_short(parts, shape, i));

    // In all but two modes, the other colors are differences to the first one.
    let has_differences = !matches!(number, 9 | 10);
    let extend = |value: i32, bits: u32| value << (32 - bits) >> (32 - bits);
    let [first, others @ ..] = &mut colors;
    for channel in 0..3 {
        if is_signed {
            first[channel] = extend(first[channel], layout.bits);
        }
        for color in others.iter_mut() {
            let value = &mut color[channel];
            if is_signed || has_differences {
                *value = extend(*value, layout.others[channel]);
            }
            if has_differences {
                let sum = value.wrapping_add(first[channel]) & ((1 << layout.bits) - 1);
                *value = if is_signed { extend(sum, layout.bits) } else { sum };
            }
        }
    }
    let colors = colors.map(|color| color.map(|value| expand(value, layout.bits, is_signed)));

    std::array::from_fn(|i| {
        let part = part(parts, shape, i);
        let weight = weight(indices[i], index_bits) as i32;
        std::array::from_fn(|channel| {
            let (a, b) = (colors[2 * part][channel], colors[2 * part + 1][channel]);
            let value = (a * (64 - weight) + b * weight + 32) >> 6;
            // The largest numbers are not used, because they are infinite.
            half(match (is_signed, value < 0) {
                (false, _) => ((value * 31) >> 6) as u16,
                (true, false) => ((value * 31) >> 5) as u16,
                (true, true) => ((-value * 31) >> 5) as u16 | 0x8000,
            })
        })
    })
}

/// Scales a number to 16 bits.
fn expand(value: i32, bits: u32, is_signed: bool) -> i32 {
    if is_signed {
        let size = value.abs();
        let size = match size {
            _ if bits >= 16 || size == 0 => size,
            _ if size >= (1 << (bits - 1)) - 1 => 0x7FFF,
            _ => ((size << 15) + 0x4000) >> (bits - 1),
        };
        return if value < 0 { -size } else { size };
    }
    match value {
        _ if bits >= 15 || value == 0 => value,
        _ if value == (1 << bits) - 1 => 0xFFFF,
        _ => ((value << 16) + 0x8000) >> bits,
    }
}
