//! Converting rows of uncompressed pixels.

use super::info::{Info, Masks};
use crate::{DecodeError, Settings};

/// Pixels read by [`read`].
pub(crate) struct Pixels {
    /// Rows from top to bottom. Pixels that are missing are zero.
    pub data: Vec<u8>,
    pub damaged: bool,
    /// Whether the file has an alpha channel that is not zero everywhere.
    pub has_alpha: bool,
}

/// Reads all rows of an image without compression. `N` is the number of bytes per
/// pixel to return. If alpha is zero in the whole image, it becomes opaque.
pub(crate) fn read<const N: usize>(
    info: &Info,
    input: &[u8],
    settings: &Settings,
) -> Result<Pixels, DecodeError> {
    let size = settings.samples(info.width, info.height, N, 1)?;
    let row_bits = info.width as u64 * info.bits_per_pixel as u64;
    // Rows are padded to four bytes. Nobody misses the padding of the last.
    let stride = row_bits.div_ceil(32) * 4;
    let needed = (stride as u128 * (info.height as u128 - 1)) + row_bits.div_ceil(8) as u128;
    let damaged = (input.len() as u128) < needed;
    if damaged && !settings.tolerant {
        return Err(DecodeError::Truncated);
    }

    let (width, height) = (info.width as usize, info.height as usize);
    let place = |y: usize| if info.top_down { y } else { height - 1 - y };
    let stride = usize::try_from(stride).unwrap_or(usize::MAX);
    let rows = || input.chunks(stride).take(height).enumerate();
    let converter = Converter::<N>::new(info);
    let mut data = vec![0; size];
    let out = data.as_chunks_mut::<N>().0;
    let is_opaque = info.masks.is_none_or(|m| m.alpha == 0);
    let mut has_alpha = false;
    for (y, row) in rows() {
        let to = &mut out[place(y) * width..][..width];
        let count = converter.convert(row, to);
        has_alpha = has_alpha || !is_opaque && to[..count].iter().any(|p| p[N - 1] != 0);
    }
    if !has_alpha && !is_opaque {
        for (y, row) in rows() {
            let count = row.len() * 8 / info.bits_per_pixel as usize;
            for pixel in out[place(y) * width..][..width].iter_mut().take(count) {
                pixel[N - 1] = 255;
            }
        }
    }
    Ok(Pixels { data, damaged, has_alpha })
}

/// Converts rows from the format of an image to RGB or RGBA, which have `N` = 3
/// or 4 bytes per pixel.
struct Converter<const N: usize> {
    bits_per_pixel: usize,
    /// Colors by index. Those that the file does not define are black.
    palette: Box<[[u8; N]; 256]>,
    channels: [Channel; 4],
    masks: Option<Masks>,
}

const BGRX: Masks = Masks { red: 0xFF0000, green: 0xFF00, blue: 0xFF, alpha: 0 };
const BGRA: Masks = Masks { alpha: 0xFF00_0000, ..BGRX };

impl<const N: usize> Converter<N> {
    fn new(info: &Info) -> Self {
        let mut palette = Box::new([opaque([0; 3]); 256]);
        for (to, &color) in palette.iter_mut().zip(&info.palette) {
            *to = opaque(color);
        }
        let masks = info.masks.unwrap_or(BGRX);
        Converter {
            bits_per_pixel: info.bits_per_pixel as usize,
            palette,
            channels: [
                Channel::new(masks.red, 0),
                Channel::new(masks.green, 0),
                Channel::new(masks.blue, 0),
                Channel::new(masks.alpha, 255),
            ],
            masks: info.masks,
        }
    }

    /// Converts the pixels that `row` holds in full, and returns how many.
    fn convert(&self, row: &[u8], out: &mut [[u8; N]]) -> usize {
        let count = out.len().min(row.len().saturating_mul(8) / self.bits_per_pixel);
        let out = &mut out[..count];
        match self.bits_per_pixel {
            1 => self.expand::<1, 8>(row, out),
            2 => self.expand::<2, 4>(row, out),
            4 => self.expand::<4, 2>(row, out),
            8 => {
                for (to, &index) in out.iter_mut().zip(row) {
                    *to = self.palette[index as usize];
                }
            }
            16 => {
                for (to, &pixel) in out.iter_mut().zip(row.as_chunks().0) {
                    *to = self.unpack(u16::from_le_bytes(pixel) as u32);
                }
            }
            24 => {
                for (to, &[b, g, r]) in out.iter_mut().zip(row.as_chunks().0) {
                    *to = opaque([r, g, b]);
                }
            }
            _ if self.masks == Some(BGRX) => {
                for (to, &[b, g, r, _]) in out.iter_mut().zip(row.as_chunks().0) {
                    *to = opaque([r, g, b]);
                }
            }
            _ if self.masks == Some(BGRA) => {
                for (to, &[b, g, r, a]) in out.iter_mut().zip(row.as_chunks().0) {
                    *to = pixel([r, g, b, a]);
                }
            }
            _ => {
                for (to, &pixel) in out.iter_mut().zip(row.as_chunks().0) {
                    *to = self.unpack(u32::from_le_bytes(pixel));
                }
            }
        }
        count
    }

    /// Looks up `COUNT` indices of `BITS` bits in each byte, highest bits first.
    fn expand<const BITS: usize, const COUNT: usize>(&self, row: &[u8], out: &mut [[u8; N]]) {
        for (to, &byte) in out.chunks_mut(COUNT).zip(row) {
            for (i, to) in to.iter_mut().enumerate() {
                *to = self.palette[byte as usize >> (8 - BITS - i * BITS) & ((1 << BITS) - 1)];
            }
        }
    }

    fn unpack(&self, value: u32) -> [u8; N] {
        std::array::from_fn(|i| self.channels[i].get(value))
    }
}

fn pixel<const N: usize>(rgba: [u8; 4]) -> [u8; N] {
    std::array::from_fn(|i| rgba[i])
}

fn opaque<const N: usize>([r, g, b]: [u8; 3]) -> [u8; N] {
    pixel([r, g, b, 255])
}

/// Some bits of a pixel, to be scaled to 8 bits.
struct Channel {
    mask: u32,
    shift: u32,
    /// Results for all values, if there are at most 256.
    table: [u8; 256],
}

impl Channel {
    /// A channel without bits always has the value `missing`.
    fn new(mask: u32, missing: u8) -> Self {
        if mask == 0 {
            return Channel { mask, shift: 0, table: [missing; 256] };
        }
        let shift = mask.trailing_zeros();
        let max = mask >> shift;
        let table = std::array::from_fn(|v| scale((v as u32).min(max), max));
        Channel { mask, shift, table }
    }

    fn get(&self, pixel: u32) -> u8 {
        let value = (pixel & self.mask) >> self.shift;
        let max = self.mask >> self.shift;
        if max <= 255 {
            self.table[value as usize & 255]
        } else {
            scale(value, max)
        }
    }
}

/// Scales from `0..=max` to `0..=255`, rounding to nearest.
fn scale(value: u32, max: u32) -> u8 {
    ((value as u64 * 255 + max as u64 / 2) / max as u64) as u8
}
