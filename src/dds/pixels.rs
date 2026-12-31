//! All the ways to store pixels, and how to read them.

use super::blocks::{bc1, bc2, bc3, bc4, bc5, Block};
use super::bptc::{bc6h, bc7};
use super::Storage;
use crate::float::{half, small_float};
use crate::{Channels, DecodeError, Samples};

/// How the pixels are stored.
pub enum Layout {
    Bc1,
    Bc2,
    Bc3,
    /// Whether the numbers are signed.
    Bc4(bool),
    Bc5(bool),
    Bc6h(bool),
    Bc7,
    /// Colors in red, green, blue and alpha.
    Palette(Box<[[u8; 4]; 256]>),
    /// Pixels of so many bytes, with the place of each channel.
    Whole {
        bytes: usize,
        channels: Channels,
        fields: [Field; 4],
    },
    /// Channels of 16 or 32 bits with floating point numbers. The first number is how many are
    /// stored, and there can be more in the image.
    Float {
        stored: usize,
        bits: usize,
        channels: Channels,
    },
    /// Three numbers with 11, 11 and 10 bits, which have no sign.
    SmallFloat,
    /// Three numbers with 9 bits, which share their exponent.
    SharedExponent,
}

/// The bits of a channel in a pixel.
#[derive(Clone, Copy)]
pub struct Field {
    shift: u32,
    /// Without any, the channel is zero, which is the middle for signed numbers.
    bits: u32,
    is_signed: bool,
}

const fn field(shift: u32, bits: u32) -> Field {
    Field { shift, bits, is_signed: false }
}

const NONE: Field = field(0, 0);

/// Channels of the same size in the order red, green, blue and alpha.
const fn regular(count: u32, bits: u32, is_signed: bool) -> Layout {
    let mut fields = [Field { is_signed, ..NONE }; 4];
    let mut i = 0;
    while i < count {
        fields[i as usize] = Field { shift: i * bits, bits, is_signed };
        i += 1;
    }
    Layout::Whole { bytes: (count * bits / 8) as usize, channels: channels(count), fields }
}

const fn channels(stored: u32) -> Channels {
    match stored {
        1 => Channels::Gray,
        4 => Channels::Rgba,
        _ => Channels::Rgb,
    }
}

const fn float(stored: usize, bits: usize) -> Layout {
    Layout::Float { stored, bits, channels: channels(stored as u32) }
}

const fn packed(bytes: usize, channels: Channels, fields: [(u32, u32); 4]) -> Layout {
    let [r, g, b, a] = fields;
    let fields = [field(r.0, r.1), field(g.0, g.1), field(b.0, b.1), field(a.0, a.1)];
    Layout::Whole { bytes, channels, fields }
}

impl Layout {
    fn with_storage(self) -> (Layout, Storage) {
        let storage = match &self {
            Layout::Bc1 => Storage::Bc1,
            Layout::Bc2 => Storage::Bc2,
            Layout::Bc3 => Storage::Bc3,
            Layout::Bc4(_) => Storage::Bc4,
            Layout::Bc5(_) => Storage::Bc5,
            Layout::Bc6h(_) => Storage::Bc6h,
            Layout::Bc7 => Storage::Bc7,
            Layout::Palette(_) => Storage::Palette,
            Layout::Whole { bytes, .. } => Storage::Plain(*bytes as u8 * 8),
            Layout::Float { stored, bits, .. } => Storage::Plain((stored * bits) as u8),
            Layout::SmallFloat | Layout::SharedExponent => Storage::Plain(32),
        };
        (self, storage)
    }

    /// The numbers of DXGI, which newer files use.
    pub fn from_dxgi(code: u32) -> Option<(Layout, Storage)> {
        use Channels::{Rgb, Rgba};
        let layout = match code {
            1..=2 => float(4, 32),
            5..=6 => float(3, 32),
            9..=10 => float(4, 16),
            11 => regular(4, 16, false),
            13 => regular(4, 16, true),
            15..=16 => float(2, 32),
            23..=24 => packed(4, Rgba, [(0, 10), (10, 10), (20, 10), (30, 2)]),
            26 => Layout::SmallFloat,
            27..=29 => regular(4, 8, false),
            31 => regular(4, 8, true),
            33..=34 => float(2, 16),
            35 => regular(2, 16, false),
            37 => regular(2, 16, true),
            39..=41 => float(1, 32),
            48..=49 => regular(2, 8, false),
            51 => regular(2, 8, true),
            53..=54 => float(1, 16),
            55..=56 => regular(1, 16, false),
            58 => regular(1, 16, true),
            60..=61 => regular(1, 8, false),
            63 => regular(1, 8, true),
            65 => packed(1, Rgba, [(0, 0), (0, 0), (0, 0), (0, 8)]),
            67 => Layout::SharedExponent,
            70..=72 => Layout::Bc1,
            73..=75 => Layout::Bc2,
            76..=78 => Layout::Bc3,
            79..=80 => Layout::Bc4(false),
            81 => Layout::Bc4(true),
            82..=83 => Layout::Bc5(false),
            84 => Layout::Bc5(true),
            85 => packed(2, Rgb, [(11, 5), (5, 6), (0, 5), (0, 0)]),
            86 => packed(2, Rgba, [(10, 5), (5, 5), (0, 5), (15, 1)]),
            87 | 90 | 91 => packed(4, Rgba, [(16, 8), (8, 8), (0, 8), (24, 8)]),
            88 | 92 | 93 => packed(4, Rgb, [(16, 8), (8, 8), (0, 8), (0, 0)]),
            94..=95 => Layout::Bc6h(false),
            96 => Layout::Bc6h(true),
            97..=99 => Layout::Bc7,
            115 => packed(2, Rgba, [(8, 4), (4, 4), (0, 4), (12, 4)]),
            _ => return None,
        };
        Some(layout.with_storage())
    }

    /// The codes of older files: four letters, or a number of Direct3D 9.
    pub fn from_code(code: [u8; 4]) -> Option<(Layout, Storage)> {
        let layout = match &code {
            b"DXT1" => Layout::Bc1,
            b"DXT2" | b"DXT3" => Layout::Bc2,
            b"DXT4" | b"DXT5" => Layout::Bc3,
            b"ATI1" | b"BC4U" => Layout::Bc4(false),
            b"BC4S" => Layout::Bc4(true),
            b"ATI2" | b"BC5U" => Layout::Bc5(false),
            b"BC5S" => Layout::Bc5(true),
            _ => match u32::from_le_bytes(code) {
                36 => regular(4, 16, false),
                110 => regular(4, 16, true),
                111 => float(1, 16),
                112 => float(2, 16),
                113 => float(4, 16),
                114 => float(1, 32),
                115 => float(2, 32),
                116 => float(4, 32),
                _ => return None,
            },
        };
        Some(layout.with_storage())
    }

    pub fn from_palette(palette: &[u8; 1024]) -> (Layout, Storage) {
        let mut colors = Box::new([[0; 4]; 256]);
        colors.copy_from_slice(palette.as_chunks().0);
        Layout::Palette(colors).with_storage()
    }

    /// Pixels where the file tells the bits of each channel.
    pub fn from_masks(
        flags: u32,
        bits: u32,
        masks: [u32; 4],
    ) -> Result<(Layout, Storage), DecodeError> {
        if !matches!(bits, 8 | 16 | 24 | 32) {
            return Err(DecodeError::Unsupported("bits per pixel"));
        }
        let (has_colors, has_gray) = (flags & 0x40 != 0, flags & 0x2_0000 != 0);
        let has_alpha = flags & 3 != 0 && masks[3] != 0;
        if !has_colors && !has_gray && !has_alpha {
            return Err(DecodeError::Unsupported("this kind of pixels"));
        }
        let find = |mask: u32| {
            let field = field(mask.trailing_zeros().min(31), mask.count_ones());
            // The bits must be side by side.
            let is_whole = mask == 0 || (mask >> field.shift).trailing_ones() == field.bits;
            is_whole.then_some(field).ok_or(DecodeError::Invalid("bits of a channel"))
        };
        let [mut r, g, b, a] = masks;
        if has_gray && bits == 8 && r & 255 == 0 {
            // Some files have it at the wrong end.
            r = 255;
        }
        let alpha = if has_alpha { find(a)? } else { NONE };
        let (fields, channels) = if has_gray {
            let channels = if has_alpha { Channels::GrayAlpha } else { Channels::Gray };
            ([find(r)?, NONE, NONE, alpha], channels)
        } else {
            let channels = if has_alpha { Channels::Rgba } else { Channels::Rgb };
            let colors = if has_colors { [r, g, b] } else { [0; 3] };
            ([find(colors[0])?, find(colors[1])?, find(colors[2])?, alpha], channels)
        };
        Ok(Layout::Whole { bytes: bits as usize / 8, channels, fields }.with_storage())
    }

    /// The channels of the image, and the bytes of a sample.
    pub fn output(&self) -> (Channels, usize) {
        match self {
            Layout::Bc1 | Layout::Bc2 | Layout::Bc3 | Layout::Bc7 => (Channels::Rgba, 1),
            Layout::Palette(_) => (Channels::Rgba, 1),
            Layout::Bc4(_) => (Channels::Gray, 1),
            Layout::Bc5(_) => (Channels::Rgb, 1),
            Layout::Bc6h(_) | Layout::SmallFloat | Layout::SharedExponent => (Channels::Rgb, 4),
            Layout::Float { channels, .. } => (*channels, 4),
            Layout::Whole { channels, .. } => (*channels, 1 + self.is_deep() as usize),
        }
    }

    /// Whether whole numbers have more than 8 bits.
    fn is_deep(&self) -> bool {
        matches!(self, Layout::Whole { fields, .. } if fields.iter().any(|field| field.bits > 8))
    }

    /// The bytes that an image takes up.
    pub fn length(&self, width: u32, height: u32) -> u64 {
        let blocks = width.div_ceil(4) as u64 * height.div_ceil(4) as u64;
        let pixels = width as u64 * height as u64;
        match self {
            Layout::Bc1 | Layout::Bc4(_) => blocks * 8,
            Layout::Bc2 | Layout::Bc3 | Layout::Bc5(_) | Layout::Bc6h(_) | Layout::Bc7 => {
                blocks * 16
            }
            Layout::Palette(_) => pixels,
            Layout::Whole { bytes, .. } => pixels * *bytes as u64,
            Layout::Float { stored, bits, .. } => pixels * (stored * bits / 8) as u64,
            Layout::SmallFloat | Layout::SharedExponent => pixels * 4,
        }
    }

    /// Decodes an image. Pixels that are missing are zero.
    pub fn decode(
        &self,
        data: &[u8],
        width: usize,
        height: usize,
        is_premultiplied: bool,
    ) -> Samples {
        let size = (width, height);
        let count = width * height;
        let channels = self.output().0.count();
        let mut samples = match self {
            Layout::Bc1 => Samples::U8(read_blocks(data, size, |block| bc1(block, false))),
            Layout::Bc2 => Samples::U8(read_blocks(data, size, bc2)),
            Layout::Bc3 => Samples::U8(read_blocks(data, size, bc3)),
            Layout::Bc4(is_signed) => {
                Samples::U8(read_blocks(data, size, |block| bc4(block, *is_signed).map(|v| [v])))
            }
            Layout::Bc5(is_signed) => {
                Samples::U8(read_blocks(data, size, |block| bc5(block, *is_signed)))
            }
            Layout::Bc6h(is_signed) => {
                Samples::F32(read_blocks(data, size, |block| bc6h(block, *is_signed)))
            }
            Layout::Bc7 => Samples::U8(read_blocks(data, size, bc7)),
            Layout::Palette(colors) => {
                let mut out: Vec<u8> = data.iter().flat_map(|&i| colors[i as usize]).collect();
                out.resize(count * channels, 0);
                Samples::U8(out)
            }
            Layout::Whole { bytes, channels: kind, fields } => {
                let used = &match kind {
                    Channels::GrayAlpha => vec![fields[0], fields[3]],
                    _ => fields[..channels].to_vec(),
                };
                let max: u64 = if self.is_deep() { 65535 } else { 255 };
                let read = |pixel: &[u8]| {
                    let pixel = pixel.iter().rev().fold(0u64, |sum, &b| sum << 8 | b as u64);
                    used.iter().map(move |field| field.read(pixel, max))
                };
                let values = data.chunks_exact(*bytes).flat_map(read);
                if max > 255 {
                    let mut out: Vec<u16> = values.map(|value| value as u16).collect();
                    out.resize(count * channels, 0);
                    Samples::U16(out)
                } else {
                    let mut out: Vec<u8> = values.map(|value| value as u8).collect();
                    out.resize(count * channels, 0);
                    Samples::U8(out)
                }
            }
            Layout::Float { stored, bits, .. } => {
                let mut out = vec![0.0; count * channels];
                let pixels = data.chunks_exact(stored * bits / 8);
                for (to, from) in out.chunks_exact_mut(channels).zip(pixels) {
                    if *bits == 16 {
                        let from = from.as_chunks().0.iter().map(|&b| half(u16::from_le_bytes(b)));
                        to.iter_mut().zip(from).for_each(|(to, value)| *to = value);
                    } else {
                        let from = from.as_chunks().0.iter().map(|&b| f32::from_le_bytes(b));
                        to.iter_mut().zip(from).for_each(|(to, value)| *to = value);
                    }
                }
                Samples::F32(out)
            }
            Layout::SmallFloat => Samples::F32(read_numbers(data, count, |pixel| {
                [
                    small_float(pixel & 0x7FF, 5, 6),
                    small_float(pixel >> 11 & 0x7FF, 5, 6),
                    small_float(pixel >> 22, 5, 5),
                ]
            })),
            Layout::SharedExponent => Samples::F32(read_numbers(data, count, |pixel| {
                let scale = ((pixel >> 27) as f32 - 24.0).exp2();
                [0, 9, 18].map(|shift| (pixel >> shift & 511) as f32 * scale)
            })),
        };
        if is_premultiplied && channels == 4 {
            divide_by_alpha(&mut samples);
        }
        samples
    }
}

impl Field {
    /// Takes the channel out of a pixel and scales it to `0..=max`.
    fn read(self, pixel: u64, max: u64) -> u64 {
        if self.bits == 0 {
            return if self.is_signed { max.div_ceil(2) } else { 0 };
        }
        let limit = (1u64 << self.bits) - 1;
        let value = pixel >> self.shift & limit;
        if !self.is_signed {
            return (value * max + limit / 2) / limit;
        }
        // The two smallest numbers mean the same.
        let middle = 1 << (self.bits - 1);
        let value = (value ^ middle).max(1) - 1;
        (value * max + (limit - 1) / 2) / (limit - 1)
    }
}

/// Reads blocks of 4x4 pixels. Those at the edges can be only partly in the image.
fn read_blocks<T: Copy + Default, const B: usize, const N: usize>(
    data: &[u8],
    (width, height): (usize, usize),
    decode: impl Fn(&[u8; B]) -> Block<[T; N]>,
) -> Vec<T> {
    let mut out = vec![T::default(); width * height * N];
    let pixels = out.as_chunks_mut::<N>().0;
    let columns = width.div_ceil(4);
    for (i, block) in data.as_chunks().0.iter().take(columns * height.div_ceil(4)).enumerate() {
        let (x, y) = (i % columns * 4, i / columns * 4);
        let block = decode(block);
        for (row, from) in pixels[y * width..].chunks_mut(width).zip(block.chunks(4)) {
            row[x..].iter_mut().zip(from).for_each(|(to, pixel)| *to = *pixel);
        }
    }
    out
}

/// Reads pixels that are one number of 32 bits.
fn read_numbers(data: &[u8], count: usize, convert: impl Fn(u32) -> [f32; 3]) -> Vec<f32> {
    let pixels = data.as_chunks().0.iter().map(|&bytes| convert(u32::from_le_bytes(bytes)));
    let mut out: Vec<f32> = pixels.flatten().collect();
    out.resize(count * 3, 0.0);
    out
}

fn divide_by_alpha(samples: &mut Samples) {
    let whole = |value: u64, alpha: u64, max: u64| {
        (value * max + alpha / 2).checked_div(alpha).unwrap_or(0).min(max)
    };
    match samples {
        Samples::U8(samples) => {
            for [colors @ .., alpha] in samples.as_chunks_mut::<4>().0 {
                colors.iter_mut().for_each(|c| *c = whole(*c as u64, *alpha as u64, 255) as u8);
            }
        }
        Samples::U16(samples) => {
            for [colors @ .., alpha] in samples.as_chunks_mut::<4>().0 {
                colors.iter_mut().for_each(|c| *c = whole(*c as u64, *alpha as u64, 65535) as u16);
            }
        }
        Samples::F32(samples) => {
            for [colors @ .., alpha] in samples.as_chunks_mut::<4>().0 {
                let alpha = *alpha;
                colors.iter_mut().for_each(|c| *c = if alpha == 0.0 { 0.0 } else { *c / alpha });
            }
        }
    }
}
