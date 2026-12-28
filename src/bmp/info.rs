//! What a BMP says about its pixels.

/// Everything about an image except its pixels. It describes the file, not the
/// decoded pixels.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Info {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Bits per pixel: 1, 2, 4, 8, 16, 24 or 32.
    pub bits_per_pixel: u8,
    /// How the pixels are compressed.
    pub compression: Compression,
    /// Whether the file stores the top row first. Most start at the bottom.
    /// Decoded pixels always start at the top.
    pub top_down: bool,
    /// Colors of an image with up to 8 bits per pixel; otherwise empty.
    pub palette: Vec<[u8; 3]>,
    /// Where the channels are in a pixel of 16 or 32 bits.
    pub masks: Option<Masks>,
    /// Pixels per metre, horizontally and vertically, if stated.
    pub pixels_per_metre: Option<(u32, u32)>,
    /// Color space of the pixels, if stated.
    pub color_space: Option<ColorSpace>,
}

/// How a file compresses its pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Compression {
    /// Not at all.
    None,
    /// Run lengths of pixels with 4 bits.
    Rle4,
    /// Run lengths of pixels with 8 bits.
    Rle8,
    /// Run lengths of pixels with 24 bits, which only OS/2 has.
    Rle24,
}

/// The bits of a pixel that belong to each channel. A channel without bits is
/// missing: colors are then zero, and alpha is opaque.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[allow(missing_docs)]
pub struct Masks {
    pub red: u32,
    pub green: u32,
    pub blue: u32,
    pub alpha: u32,
}

/// The color space of an image.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ColorSpace {
    /// sRGB, also if the file asks for the default color space of Windows.
    Srgb,
    /// Described by its primaries and gamma.
    Calibrated {
        /// X, Y and Z of the red, green and blue primaries, times 2^30.
        primaries: [[u32; 3]; 3],
        /// Gamma of red, green and blue, times 2^16.
        gamma: [u32; 3],
    },
    /// An embedded ICC profile.
    Icc(Vec<u8>),
}
