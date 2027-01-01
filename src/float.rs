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

/// Rounds to half precision, to an even number in the middle. Large numbers become infinite.
pub(crate) fn to_half(value: f32) -> u16 {
    let bits = value.to_bits();
    let sign = (bits >> 16) as u16 & 0x8000;
    let size = f32::from_bits(bits & 0x7FFF_FFFF);
    sign | if size < 1.0 / 16384.0 {
        // The smallest numbers have the same distance to each other. The sum rounds to it.
        let rounded = size + 0.5;
        (rounded.to_bits() - 0.5f32.to_bits()) as u16
    } else if size.is_nan() {
        0x7E00
    } else {
        // The lowest 13 bits go away, and the exponent has another start.
        let bits = size.to_bits() - (112 << 23);
        let rounded = (bits + 0xFFF + (bits >> 13 & 1)) >> 13;
        rounded.min(0x7C00) as u16
    }
}

#[cfg(test)]
mod tests {
    use super::{half, small_float, to_half};

    #[test]
    fn all_halves() {
        for bits in 0..=u16::MAX {
            let (a, b) = (half(bits), small_float(bits as u32, 5, 10));
            assert!(a == b || a.is_nan() && b.is_nan(), "{bits:#X}");
        }
    }

    #[test]
    fn rounding() {
        for bits in 0..0x7C00 {
            let (low, high) = (half(bits), if bits < 0x7BFF { half(bits + 1) } else { 65536.0 });
            let middle = (low + high) / 2.0;
            let even = bits + bits % 2;
            assert_eq!([low, middle].map(to_half), [bits, even]);
            assert_eq!([middle.next_down(), middle.next_up()].map(to_half), [bits, bits + 1]);
            assert_eq!(to_half(-low), bits | 0x8000);
        }
        assert_eq!([f32::MAX, f32::INFINITY].map(to_half), [0x7C00; 2]);
        assert!(half(to_half(f32::NAN)).is_nan());
    }
}
