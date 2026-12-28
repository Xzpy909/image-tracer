//! Turning decompressed bytes into samples.

use super::directory::number;
use super::SampleFormat;

/// How a sample is stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Stored {
    pub bits: usize,
    pub format: SampleFormat,
    pub little_endian: bool,
}

/// Undoes the prediction from the pixel to the left, for samples of whole bytes.
/// `channels` is how many samples a pixel has in these rows.
pub(crate) fn undo_differences(row: &mut [u8], channels: usize, stored: Stored) {
    let bytes = stored.bits / 8;
    if bytes == 1 {
        for i in channels..row.len() {
            row[i] = row[i].wrapping_add(row[i - channels]);
        }
        return;
    }
    let step = channels * bytes;
    for i in (step..(row.len() + 1).saturating_sub(bytes)).step_by(bytes) {
        let before = number(&row[i - step..][..bytes], stored.little_endian);
        let sum = number(&row[i..][..bytes], stored.little_endian).wrapping_add(before);
        let to = &mut row[i..][..bytes];
        if stored.little_endian {
            to.copy_from_slice(&sum.to_le_bytes()[..bytes]);
        } else {
            to.copy_from_slice(&sum.to_be_bytes()[8 - bytes..]);
        }
    }
}

/// Undoes the prediction for floating point samples: the first bytes of all samples come
/// first, then all second ones and so on, as differences. The result has the highest byte
/// of each sample first.
pub(crate) fn undo_float_differences(row: &mut [u8], channels: usize, bits: usize) {
    for i in channels..row.len() {
        row[i] = row[i].wrapping_add(row[i - channels]);
    }
    let bytes = bits / 8;
    let count = row.len() / bytes;
    let planes = row.to_vec();
    for (i, sample) in row.chunks_exact_mut(bytes).enumerate() {
        for (byte, to) in sample.iter_mut().enumerate() {
            *to = planes[byte * count + i];
        }
    }
}

/// Reads whole numbers of up to 32 bits from a row. Those that are not made of whole bytes
/// have the highest bit first.
pub(crate) fn integers(row: &[u8], stored: Stored) -> impl Iterator<Item = u32> + '_ {
    let Stored { bits, little_endian, .. } = stored;
    let count = row.len() * 8 / bits;
    (0..count).map(move |i| match bits {
        8 => row[i] as u32,
        16 | 24 | 32 => number(&row[i * bits / 8..][..bits / 8], little_endian) as u32,
        _ => {
            let start = i * bits;
            let bytes = &row[start / 8..(start + bits).div_ceil(8)];
            let end = bytes.len() * 8 - start % 8 - bits;
            (number(bytes, false) >> end) as u32 & ((1u64 << bits) - 1) as u32
        }
    })
}

/// Reads a number with a sign, `exponent` bits and then `fraction` bits.
fn small_float(bits: u32, exponent: u32, fraction: u32) -> f32 {
    let sign = if bits >> (exponent + fraction) & 1 == 1 { -1.0 } else { 1.0 };
    let largest = (1 << exponent) - 1;
    let power = bits >> fraction & largest;
    let bias = (largest / 2) as i32;
    let part = (bits & ((1 << fraction) - 1)) as f32 / (1u32 << fraction) as f32;
    sign * match power {
        0 => part * 2f32.powi(1 - bias),
        _ if power == largest && part == 0.0 => f32::INFINITY,
        _ if power == largest => f32::NAN,
        _ => (1.0 + part) * 2f32.powi(power as i32 - bias),
    }
}

/// What the samples of an [`Image`](crate::Image) can be.
pub(crate) trait Sample: Copy + Default + PartialEq {
    const MAX: Self;
    /// Half of the largest, rounded up.
    const MIDDLE: Self;
    /// Adds a row of samples to `out`.
    fn read(row: &[u8], stored: Stored, out: &mut Vec<Self>);
    /// The largest minus this.
    fn invert(self) -> Self;
    /// `self * other`, where the largest counts as 1.
    fn times(self, other: Self) -> Self;
    /// `self / other`, but not more than the largest. Dividing by zero gives zero.
    fn over(self, other: Self) -> Self;
}

macro_rules! whole_numbers {
    ($type:ty) => {
        impl Sample for $type {
            const MAX: Self = <$type>::MAX;
            const MIDDLE: Self = <$type>::MAX / 2 + 1;

            fn read(row: &[u8], stored: Stored, out: &mut Vec<Self>) {
                let bits = stored.bits;
                // The smallest number becomes zero. But files that say this about 8 bits do
                // not mean it, and no other program believes them.
                let flip = match stored.format {
                    SampleFormat::Signed if bits > 8 => 1 << (bits - 1),
                    _ => 0,
                };
                let numbers = integers(row, stored).map(|number| number ^ flip);
                if bits == Self::BITS as usize {
                    out.extend(numbers.map(|number| number as Self));
                } else {
                    let largest = (1u64 << bits) - 1;
                    let scale = |number| number as u64 * Self::MAX as u64 + largest / 2;
                    out.extend(numbers.map(|number| (scale(number) / largest) as Self));
                }
            }

            fn invert(self) -> Self {
                Self::MAX - self
            }

            fn times(self, other: Self) -> Self {
                let max = Self::MAX as u64;
                ((self as u64 * other as u64 + max / 2) / max) as Self
            }

            fn over(self, other: Self) -> Self {
                let (max, other) = (Self::MAX as u64, other as u64);
                let result = (self as u64 * max + other / 2).checked_div(other);
                result.unwrap_or(0).min(max) as Self
            }
        }
    };
}

whole_numbers!(u8);
whole_numbers!(u16);

impl Sample for f32 {
    const MAX: Self = 1.0;
    const MIDDLE: Self = 0.5;

    fn read(row: &[u8], stored: Stored, out: &mut Vec<Self>) {
        let Stored { bits, little_endian, .. } = stored;
        out.extend(row.chunks_exact(bits / 8).map(|bytes| {
            let number = number(bytes, little_endian);
            match bits {
                16 => small_float(number as u32, 5, 10),
                24 => small_float(number as u32, 7, 16),
                32 => f32::from_bits(number as u32),
                _ => f64::from_bits(number) as f32,
            }
        }));
    }

    fn invert(self) -> Self {
        1.0 - self
    }

    fn times(self, other: Self) -> Self {
        self * other
    }

    fn over(self, other: Self) -> Self {
        // Light can be brighter than white here.
        if other == 0.0 {
            0.0
        } else {
            self / other
        }
    }
}
