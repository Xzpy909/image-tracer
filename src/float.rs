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
    small_float(bits as u32, 5, 10)
}
