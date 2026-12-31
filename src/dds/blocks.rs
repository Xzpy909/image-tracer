//! Blocks of 4x4 pixels, which graphics cards read directly: BC1 to BC5. BC6H and BC7 have a
//! file of their own.

/// The pixels of a block, in rows.
pub type Block<T> = [T; 16];

/// The colors that a pixel of a block can have.
fn palette(data: &[u8; 8], has_four: bool) -> [[u8; 4]; 4] {
    let [a, b] = [0, 2].map(|at| u16::from_le_bytes([data[at], data[at + 1]]));
    let unpack = |color: u16| {
        let [r, g, b] = [color >> 11, color >> 5 & 63, color & 31];
        [r << 3 | r >> 2, g << 2 | g >> 4, b << 3 | b >> 2]
    };
    let mix = |f: fn(u16, u16) -> u16| {
        let (a, b) = (unpack(a), unpack(b));
        let [r, g, b] = [0, 1, 2].map(|i| f(a[i], b[i]) as u8);
        [r, g, b, 255]
    };
    let ends = [mix(|a, _| a), mix(|_, b| b)];
    if has_four || a > b {
        [ends[0], ends[1], mix(|a, b| (2 * a + b + 1) / 3), mix(|a, b| (a + 2 * b + 1) / 3)]
    } else {
        // The last one is transparent.
        [ends[0], ends[1], mix(|a, b| (a + b) / 2), [0; 4]]
    }
}

/// BC1, also known as DXT1. In BC2 and BC3, all four colors are opaque.
pub fn bc1(data: &[u8; 8], has_four: bool) -> Block<[u8; 4]> {
    let palette = palette(data, has_four);
    std::array::from_fn(|i| palette[(data[4 + i / 4] >> (i % 4 * 2) & 3) as usize])
}

/// BC2, also known as DXT2 and DXT3. Alpha has 4 bits.
pub fn bc2(data: &[u8; 16]) -> Block<[u8; 4]> {
    let (alpha, colors) = split(data);
    let mut block = bc1(colors, true);
    for (i, pixel) in block.iter_mut().enumerate() {
        pixel[3] = (alpha[i / 2] >> (i % 2 * 4) & 15) * 17;
    }
    block
}

/// BC3, also known as DXT4 and DXT5.
pub fn bc3(data: &[u8; 16]) -> Block<[u8; 4]> {
    let (alpha, colors) = split(data);
    let mut block = bc1(colors, true);
    let alpha = bc4(alpha, false);
    block.iter_mut().zip(alpha).for_each(|(pixel, alpha)| pixel[3] = alpha);
    block
}

/// BC4, also known as ATI1. Signed numbers are moved, so that the smallest is zero.
pub fn bc4(data: &[u8; 8], is_signed: bool) -> Block<u8> {
    let [a, b, bits @ ..] = *data;
    let bits = bits.iter().rev().fold(0u64, |sum, &byte| sum << 8 | byte as u64);
    // -128 means the same as -127.
    let read = |end: u8| if is_signed { (end as i8).max(-127) as i32 + 127 } else { end as i32 };
    let max = if is_signed { 254 } else { 255 };
    let (a, b) = (read(a), read(b));
    let values: [i32; 8] = std::array::from_fn(|i| {
        let i = i as i32;
        match i {
            0 => a,
            1 => b,
            _ if a > b => ((8 - i) * a + (i - 1) * b + 3) / 7,
            6 => 0,
            7 => max,
            _ => ((6 - i) * a + (i - 1) * b + 2) / 5,
        }
    });
    std::array::from_fn(|i| {
        let value = values[(bits >> (3 * i) & 7) as usize];
        ((value * 255 + max / 2) / max) as u8
    })
}

/// BC5, also known as ATI2: red and green. Blue is zero, which is
/// the middle for signed numbers.
pub fn bc5(data: &[u8; 16], is_signed: bool) -> Block<[u8; 3]> {
    let (red, green) = split(data);
    let (red, green) = (bc4(red, is_signed), bc4(green, is_signed));
    std::array::from_fn(|i| [red[i], green[i], if is_signed { 128 } else { 0 }])
}

fn split(data: &[u8; 16]) -> (&[u8; 8], &[u8; 8]) {
    let ([first, second], _) = data.as_chunks() else { unreachable!("16 bytes") };
    (first, second)
}
