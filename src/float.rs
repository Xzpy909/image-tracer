//! Floating point numbers that are smaller than those of Rust.

/// Reads a number with a sign, `exponent` bits and then `fraction` bits.
pub(crate) fn small_float(bits: u32, exponent: u32, fraction: u32) -> f32 {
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

/// A number with half precision.
pub(crate) fn half(bits: u16) -> f32 {
    let sign = (bits as u32 >> 15) << 31;
    let rest = (bits as u32 & 0x7FFF) << 13;
    let value = match bits >> 10 & 31 {
        // Too small for an exponent of its own.
        0 => ((bits & 0x3FF) as f32 / 16_777_216.0).to_bits(),
        // Infinite or not a number.
        31 => rest | 255 << 23,
        _ => rest + (112 << 23),
    };
    f32::from_bits(sign | value)
}

#[cfg(test)]
mod tests {
    use super::{half, small_float};

    #[test]
    fn all_halves() {
        for bits in 0..=u16::MAX {
            let (a, b) = (half(bits), small_float(bits as u32, 5, 10));
            assert!(a == b || a.is_nan() && b.is_nan(), "{bits:#X}");
        }
    }
}
