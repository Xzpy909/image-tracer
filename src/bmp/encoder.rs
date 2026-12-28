//! The BMP encoder.

use super::info::ColorSpace;
use super::rle_encoder;
use crate::EncodeError;

/// How the bytes of pixels for the encoder are laid out. Rows follow each other from
/// top to bottom without padding.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ColorType {
    /// Three bytes per pixel: red, green, blue.
    Rgb8,
    /// Four bytes per pixel: red, green, blue, alpha (not premultiplied).
    Rgba8,
}

impl ColorType {
    /// The number of bytes one pixel takes.
    pub const fn bytes_per_pixel(self) -> usize {
        match self {
            ColorType::Rgb8 => 3,
            ColorType::Rgba8 => 4,
        }
    }
}

/// How to store the pixels. All ways keep them exactly.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Storage {
    /// 24 bits per pixel, or 32 if any pixel is not opaque.
    #[default]
    TrueColor,
    /// Images with up to 256 colors, all opaque, get a palette and 1, 4 or 8 bits
    /// per pixel. Others are stored as true color.
    Palette,
    /// Like `Palette`, but with run lengths if that is smaller. This makes the
    /// smallest files, but not every program reads them.
    RunLengths,
}

/// Encodes images as BMP.
///
/// ```
/// use image_tracer::bmp::{ColorType, Encoder, Storage};
///
/// let pixels = [255, 0, 0, 0, 0, 255]; // a red and a blue one
/// let file = Encoder::new(2, 1, ColorType::Rgb8).storage(Storage::Palette).encode(&pixels)?;
///
/// assert_eq!(image_tracer::decode(&file).unwrap().to_rgb8(), pixels);
/// # Ok::<(), image_tracer::EncodeError>(())
/// ```
///
/// One kind of image does not come back the same: if alpha is zero everywhere,
/// programs take the image for an opaque one, as [`Decoder`](super::Decoder) does.
#[derive(Clone, Debug)]
pub struct Encoder {
    width: u32,
    height: u32,
    color_type: ColorType,
    storage: Storage,
    pixels_per_metre: Option<(u32, u32)>,
    color_space: Option<ColorSpace>,
}

impl Encoder {
    /// An encoder for images of this size, with pixels laid out like this.
    pub fn new(width: u32, height: u32, color_type: ColorType) -> Self {
        Encoder {
            width,
            height,
            color_type,
            storage: Storage::default(),
            pixels_per_metre: None,
            color_space: None,
        }
    }

    /// Sets how to store the pixels. The default is [`Storage::TrueColor`].
    pub fn storage(mut self, storage: Storage) -> Self {
        self.storage = storage;
        self
    }

    /// Sets how many pixels there are in a metre, horizontally and vertically.
    /// 72 dpi are 2835 pixels per metre.
    pub fn pixels_per_metre(mut self, density: Option<(u32, u32)>) -> Self {
        self.pixels_per_metre = density;
        self
    }

    /// Sets the color space that the file states. Pixels are not converted.
    ///
    /// Files without one are taken for sRGB. Those with alpha always say so, as
    /// their header cannot leave it out.
    pub fn color_space(mut self, color_space: Option<ColorSpace>) -> Self {
        self.color_space = color_space;
        self
    }

    /// Encodes an image. Rows follow each other from top to bottom without padding.
    pub fn encode(&self, pixels: &[u8]) -> Result<Vec<u8>, EncodeError> {
        self.check(pixels)?;
        match self.color_type {
            ColorType::Rgb8 => self.encode_pixels(pixels.as_chunks::<3>().0),
            ColorType::Rgba8 => self.encode_pixels(pixels.as_chunks::<4>().0),
        }
    }

    fn check(&self, pixels: &[u8]) -> Result<(), EncodeError> {
        let valid = 1..=i32::MAX as u32;
        if !valid.contains(&self.width) || !valid.contains(&self.height) {
            return Err(EncodeError::Invalid("image dimensions"));
        }
        if self.pixels_per_metre.is_some_and(|(x, y)| !valid.contains(&x) || !valid.contains(&y)) {
            return Err(EncodeError::Invalid("pixel density"));
        }
        if self.color_space == Some(ColorSpace::Icc(Vec::new())) {
            return Err(EncodeError::Invalid("empty ICC profile"));
        }
        let expected =
            self.width as u128 * self.height as u128 * self.color_type.bytes_per_pixel() as u128;
        if pixels.len() as u128 != expected {
            let expected = usize::try_from(expected).unwrap_or(usize::MAX);
            return Err(EncodeError::WrongLength { expected, actual: pixels.len() });
        }
        Ok(())
    }

    fn encode_pixels<const N: usize>(&self, pixels: &[[u8; N]]) -> Result<Vec<u8>, EncodeError> {
        let width = self.width as usize;
        if N == 4 && pixels.iter().any(|p| p[N - 1] != 255) {
            return self.write(32, &[], width * 4, |row, out| {
                for (p, to) in pixels[row * width..].iter().zip(out.as_chunks_mut().0) {
                    *to = [p[2], p[1], p[0], p[N - 1]];
                }
            });
        }
        let palette = match self.storage {
            Storage::TrueColor => None,
            _ => Palette::new(pixels),
        };
        let Some(Palette { colors, indices }) = palette else {
            return self.write(24, &[], width * 3, |row, out| {
                for (p, to) in pixels[row * width..].iter().zip(out.as_chunks_mut().0) {
                    *to = [p[2], p[1], p[0]];
                }
            });
        };
        // Two bits are not something that many programs read.
        let bits = match colors.len() {
            ..=2 => 1,
            3..=16 => 4,
            _ => 8,
        };
        if self.storage == Storage::RunLengths {
            let run_bits = bits.max(4);
            let data = rle_encoder::encode(&indices, width, run_bits);
            let plain = stride(self.width, bits) * self.height as u64;
            if (data.len() as u64) < plain {
                return self.write_run_lengths(run_bits, &colors, &data);
            }
        }
        self.write(bits, &colors, (width * bits).div_ceil(8), |row, out| {
            let row = &indices[row * width..][..width];
            for (to, pixels) in out.iter_mut().zip(row.chunks(8 / bits)) {
                for (i, &index) in pixels.iter().enumerate() {
                    *to |= index << (8 - bits - i * bits);
                }
            }
        })
    }

    /// Writes a file without compression. `fill` gets the number of a row,
    /// counted from the top, and zeros to put `row_bytes` bytes of it into.
    fn write(
        &self,
        bits: usize,
        colors: &[[u8; 3]],
        row_bytes: usize,
        fill: impl Fn(usize, &mut [u8]),
    ) -> Result<Vec<u8>, EncodeError> {
        let size = stride(self.width, bits) * self.height as u64;
        let method = if bits == 32 { 3 } else { 0 };
        let mut out = self.start(bits, method, colors, size)?;
        let start = out.len();
        out.resize(start + size as usize, 0);
        let rows = out[start..].chunks_exact_mut(stride(self.width, bits) as usize);
        for (row, to) in (0..self.height as usize).rev().zip(rows) {
            fill(row, &mut to[..row_bytes]);
        }
        Ok(self.finish(out))
    }

    fn write_run_lengths(
        &self,
        bits: usize,
        colors: &[[u8; 3]],
        data: &[u8],
    ) -> Result<Vec<u8>, EncodeError> {
        let method = if bits == 8 { 1 } else { 2 };
        let mut out = self.start(bits, method, colors, data.len() as u64)?;
        out.extend(data);
        Ok(self.finish(out))
    }

    fn profile(&self) -> &[u8] {
        match &self.color_space {
            Some(ColorSpace::Icc(profile)) => profile,
            _ => &[],
        }
    }

    /// Writes everything up to the pixels, which will take `size` bytes.
    fn start(
        &self,
        bits: usize,
        method: u32,
        colors: &[[u8; 3]],
        size: u64,
    ) -> Result<Vec<u8>, EncodeError> {
        let has_alpha = bits == 32;
        // The oldest version that has all it takes is read by most programs.
        let header: u32 = match &self.color_space {
            Some(ColorSpace::Icc(_)) => 124,
            None if !has_alpha => 40,
            _ => 108,
        };
        let pixels_at = 14 + header + 4 * colors.len() as u32;
        let profile = self.profile();
        let file_size = pixels_at as u64 + size + profile.len() as u64;
        let file_size = u32::try_from(file_size).map_err(|_| EncodeError::TooLarge)?;
        let capacity = usize::try_from(file_size).map_err(|_| EncodeError::TooLarge)?;

        let mut out = Vec::with_capacity(capacity);
        out.extend(b"BM");
        let mut put = |numbers: &[u32]| out.extend(numbers.iter().flat_map(|n| n.to_le_bytes()));
        let (x, y) = self.pixels_per_metre.unwrap_or((0, 0));
        let planes_and_bits = 1 | (bits as u32) << 16;
        put(&[file_size, 0, pixels_at]);
        put(&[header, self.width, self.height, planes_and_bits, method, size as u32, x, y]);
        put(&[colors.len() as u32, 0]);
        if header > 40 {
            let masks = [0xFF_0000, 0xFF00, 0xFF, 0xFF00_0000];
            put(&if has_alpha { masks } else { [0; 4] });
            let (kind, primaries, gamma) = match &self.color_space {
                Some(ColorSpace::Calibrated { primaries, gamma }) => ([0; 4], *primaries, *gamma),
                Some(ColorSpace::Icc(_)) => (*b"MBED", [[0; 3]; 3], [0; 3]),
                _ => (*b"sRGB", [[0; 3]; 3], [0; 3]),
            };
            put(&[u32::from_be_bytes(kind)]);
            put(primaries.as_flattened());
            put(&gamma);
        }
        if header > 108 {
            // The profile is found from the start of this header. The first
            // number asks for the perceptual rendering intent, for pictures.
            put(&[4, pixels_at - 14 + size as u32, profile.len() as u32, 0]);
        }
        out.extend(colors.iter().flat_map(|&[r, g, b]| [b, g, r, 0]));
        Ok(out)
    }

    fn finish(&self, mut out: Vec<u8>) -> Vec<u8> {
        out.extend(self.profile());
        out
    }
}

/// Encodes 8-bit RGB pixels, `width * height * 3` bytes, with default settings.
pub fn encode_rgb8(width: u32, height: u32, pixels: &[u8]) -> Result<Vec<u8>, EncodeError> {
    Encoder::new(width, height, ColorType::Rgb8).encode(pixels)
}

/// Encodes 8-bit RGBA pixels, `width * height * 4` bytes, with default settings.
pub fn encode_rgba8(width: u32, height: u32, pixels: &[u8]) -> Result<Vec<u8>, EncodeError> {
    Encoder::new(width, height, ColorType::Rgba8).encode(pixels)
}

/// Bytes per row with its padding.
fn stride(width: u32, bits: usize) -> u64 {
    (width as u64 * bits as u64).div_ceil(32) * 4
}

/// An image with up to 256 colors.
struct Palette {
    /// Sorted, so that black comes first and white last.
    colors: Vec<[u8; 3]>,
    /// The color of each pixel.
    indices: Vec<u8>,
}

impl Palette {
    /// Returns `None` if there are too many colors. Ignores alpha.
    fn new<const N: usize>(pixels: &[[u8; N]]) -> Option<Self> {
        const SLOTS: usize = 1024;
        const EMPTY: u32 = u32::MAX;
        // A hash table of colors and the order they were found in.
        let mut slots = [(EMPTY, 0u8); SLOTS];
        let mut found = Vec::new();
        let mut indices = Vec::with_capacity(pixels.len());
        let mut last = (EMPTY, 0);
        for p in pixels {
            let color = u32::from_be_bytes([0, p[0], p[1], p[2]]);
            if color != last.0 {
                let mut slot = (color.wrapping_mul(0x9E37_79B1) >> 22) as usize;
                while slots[slot].0 != color {
                    if slots[slot].0 == EMPTY {
                        slots[slot] = (color, u8::try_from(found.len()).ok()?);
                        found.push([p[0], p[1], p[2]]);
                        break;
                    }
                    slot = (slot + 1) % SLOTS;
                }
                last = slots[slot];
            }
            indices.push(last.1);
        }
        let mut colors = found.clone();
        colors.sort_unstable();
        let mut order = [0; 256];
        for (to, color) in order.iter_mut().zip(&found) {
            *to = colors.partition_point(|c| c < color) as u8;
        }
        indices.iter_mut().for_each(|i| *i = order[*i as usize]);
        Some(Palette { colors, indices })
    }
}
