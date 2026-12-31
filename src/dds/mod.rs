//! DDS, the textures of games.
//!
//! ```no_run
//! use image_tracer::dds;
//!
//! let file = std::fs::read("texture.dds")?;
//! let decoder = dds::Decoder::new(&file);
//! let image = decoder.decode()?;
//! // The fourth side of a cube, at half the size.
//! let side = decoder.decode_at(dds::Place { layer: 3, level: 1, slice: 0 })?;
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

mod blocks;
mod bptc;
mod pixels;

use crate::{DecodeError, Image};
use pixels::Layout;

const HEADER: usize = 128;

pub(crate) fn is_dds(file: &[u8]) -> bool {
    file.starts_with(b"DDS \x7C\0\0\0")
}

/// Everything about a file except its pixels.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Info {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// The number of slices behind each other, which is 1 for all but volumes.
    pub depth: u32,
    /// The number of sizes of the image. Each has half the width, height and depth of the one
    /// before it.
    pub levels: u32,
    /// The number of images. Each cube has six, one for each side.
    pub layers: u32,
    /// Whether the images are sides of cubes, in the order +X, -X, +Y, -Y, +Z, -Z.
    pub is_cube: bool,
    /// How the pixels are stored.
    pub storage: Storage,
    /// Whether the colors were multiplied with alpha. The decoder reverts that.
    pub premultiplied: bool,
}

/// How pixels are stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Storage {
    /// Blocks of colors, maybe with transparent pixels. Also known as DXT1.
    Bc1,
    /// Blocks with 4 bits of alpha. Also known as DXT2 and DXT3.
    Bc2,
    /// Blocks with smooth alpha. Also known as DXT4 and DXT5.
    Bc3,
    /// Blocks with one channel. Also known as ATI1.
    Bc4,
    /// Blocks with two channels. Also known as ATI2.
    Bc5,
    /// Blocks with floating point colors.
    Bc6h,
    /// Blocks with better colors, and maybe alpha.
    Bc7,
    /// Indices of colors in a palette.
    Palette,
    /// Pixels without compression, with so many bits.
    Plain(u8),
}

/// One of the images in a file.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Place {
    /// The number of the image, or of the side of a cube.
    pub layer: u32,
    /// The size. 0 is the largest.
    pub level: u32,
    /// The slice of a volume.
    pub slice: u32,
}

decoder! {
    /// Decodes a DDS file held in memory.
    ///
    /// Files with one channel give gray images, and those with two become red and green.
    /// Signed numbers are moved, so that the smallest becomes zero.
}

struct Header<'a> {
    info: Info,
    layout: Layout,
    pixels: &'a [u8],
}

impl Decoder<'_> {
    /// Reads everything but the pixels.
    pub fn read_info(&self) -> Result<Info, DecodeError> {
        Ok(read_header(self.file)?.info)
    }

    /// Decodes the first image in its largest size.
    pub fn decode(&self) -> Result<Image, DecodeError> {
        self.decode_at(Place::default())
    }

    /// Decodes one of the images.
    pub fn decode_at(&self, place: Place) -> Result<Image, DecodeError> {
        let Header { info, layout, pixels } = read_header(self.file)?;
        let size = |level: u32| {
            [info.width, info.height, info.depth].map(|size| (size >> level.min(31)).max(1))
        };
        let [width, height, depth] = size(place.level);
        if place.layer >= info.layers || place.level >= info.levels || place.slice >= depth {
            return Err(DecodeError::Invalid("no such image"));
        }
        let (channels, bytes) = layout.output();
        self.settings.samples(width, height, channels.count(), bytes)?;

        let length = |level: u32| {
            let [width, height, depth] = size(level);
            layout.length(width, height) as u128 * depth as u128
        };
        let layer: u128 = (0..info.levels).map(length).sum();
        let start = layer * place.layer as u128
            + (0..place.level).map(length).sum::<u128>()
            + layout.length(width, height) as u128 * place.slice as u128;
        let start = usize::try_from(start).unwrap_or(usize::MAX);
        let stored = pixels.get(start..).unwrap_or_default();
        let length = layout.length(width, height);
        let is_short = (stored.len() as u64) < length;
        let result = if is_short { Err(DecodeError::Truncated) } else { Ok(()) };
        let damaged = self.settings.check(result)?;
        let stored = &stored[..stored.len().min(length as usize)];
        let samples = layout.decode(stored, width as usize, height as usize, info.premultiplied);
        Ok(Image { damaged, ..Image::new(width, height, channels, samples) })
    }
}

fn read_header(file: &[u8]) -> Result<Header<'_>, DecodeError> {
    if !is_dds(file) {
        return Err(DecodeError::UnknownFormat);
    }
    let (header, mut pixels) = file.split_first_chunk::<HEADER>().ok_or(DecodeError::Truncated)?;
    // After the mark, everything is a number of 4 bytes.
    let numbers = header.as_chunks::<4>().0;
    let number = |at: usize| u32::from_le_bytes(numbers[at]);
    let (flags, height, width) = (number(2), number(3), number(4));
    let (caps, kind) = (number(27), number(28));
    if width == 0 || height == 0 {
        return Err(DecodeError::Invalid("image dimensions"));
    }
    let is_volume = kind & 0x20_0000 != 0;
    let mut depth = if is_volume && flags & 0x80_0000 != 0 { number(6).max(1) } else { 1 };
    let has_levels = flags & 0x2_0000 != 0 || caps & 0x40_0000 != 0;
    let levels = if has_levels { number(7).max(1) } else { 1 };
    // Smaller than one pixel is not possible.
    let most = width.max(height).max(depth).ilog2() + 1;
    let mut is_cube = kind & 0x200 != 0;
    let mut layers = if is_cube { (kind & 0xFC00).count_ones().max(1) } else { 1 };

    let format = number(20);
    let code = numbers[21];
    let mut premultiplied = false;
    let (layout, storage) = if format & 4 != 0 && &code == b"DX10" {
        let (more, rest) = pixels.split_first_chunk::<20>().ok_or(DecodeError::Truncated)?;
        pixels = rest;
        let more = more.as_chunks::<4>().0;
        let [code, dimension, flags, count, alpha] =
            std::array::from_fn(|i| u32::from_le_bytes(more[i]));
        is_cube = flags & 4 != 0;
        layers = count.max(1).saturating_mul(if is_cube { 6 } else { 1 });
        if dimension != 4 {
            depth = 1;
        } else {
            depth = number(6).max(1);
        }
        premultiplied = alpha & 7 == 2;
        Layout::from_dxgi(code).ok_or(DecodeError::Unsupported("this kind of pixels"))?
    } else if format & 4 != 0 {
        premultiplied = matches!(&code, b"DXT2" | b"DXT4");
        Layout::from_code(code).ok_or(DecodeError::Unsupported("this kind of pixels"))?
    } else {
        let bits = number(22);
        let masks = [23, 24, 25, 26].map(number);
        if format & 0x20 != 0 {
            // The number of bits is often wrong here.
            let (palette, rest) =
                pixels.split_first_chunk::<1024>().ok_or(DecodeError::Truncated)?;
            pixels = rest;
            Layout::from_palette(palette)
        } else {
            Layout::from_masks(format, bits, masks)?
        }
    };
    let levels = levels.min(most);
    Ok(Header {
        info: Info { width, height, depth, levels, layers, is_cube, storage, premultiplied },
        layout,
        pixels,
    })
}
