//! BMP, the bitmaps of Windows and OS/2.
//!
//! ```
//! use image_tracer::bmp;
//!
//! let pixels = [255, 0, 0, 255, 0, 0, 255, 128]; // two RGBA pixels
//! let file = bmp::encode_rgba8(2, 1, &pixels)?;
//!
//! let image = bmp::Decoder::new(&file).decode()?;
//! assert_eq!((image.width, image.height), (2, 1));
//! assert_eq!(image.to_rgba8(), pixels);
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! What a file says about its color space is in [`Info::color_space`] for the
//! caller to apply.

mod encoder;
pub(crate) mod header;
mod info;
pub(crate) mod pixels;
mod rle;
mod rle_encoder;

pub use encoder::{encode_rgb8, encode_rgba8, ColorType, Encoder, Storage};
pub use info::*;

use crate::{Channels, DecodeError, Image, Samples, Settings};
use header::Header;

pub(crate) fn is_bmp(file: &[u8]) -> bool {
    // Arrays of OS/2 have another header in front.
    file.starts_with(b"BM") || (file.starts_with(b"BA") && file.get(14..16) == Some(b"BM"))
}

/// Decodes a BMP held in memory.
///
/// Images have 8 bits per sample. Channels of more or fewer are scaled. Indices
/// without a color in the palette are black.
///
/// Pixels are opaque unless the file says where to find alpha. In files with 32
/// bits per pixel that do not, the fourth byte has no defined meaning and is
/// ignored. If alpha is zero in the whole image, its writer did not mean it, and
/// the image is opaque too. Web browsers do the same.
#[derive(Clone, Debug)]
pub struct Decoder<'a> {
    file: &'a [u8],
    settings: Settings,
}

impl<'a> Decoder<'a> {
    /// A decoder for the given file contents. Nothing is read yet.
    pub fn new(file: &'a [u8]) -> Self {
        Decoder { file, settings: Settings::default() }
    }

    /// Sets the most bytes the pixels of an image may take up, as a guard
    /// against files that claim to be huge. The default is 1 GiB. Images with
    /// run lengths need four bytes per pixel while they are decoded.
    pub fn max_bytes(mut self, max_bytes: usize) -> Self {
        self.settings.max_bytes = max_bytes;
        self
    }

    /// Whether to get what can be got from damaged files. Pixels that cannot be
    /// read are left zero, which is black, or transparent in RGBA. Meant for
    /// viewers. [`Image::damaged`] tells whether that happened.
    pub fn tolerant(mut self, tolerant: bool) -> Self {
        self.settings.tolerant = tolerant;
        self
    }

    /// Reads everything but the pixels. The start of a file is enough, except
    /// for an ICC profile, which comes after the pixels.
    pub fn read_info(&self) -> Result<Info, DecodeError> {
        Ok(header::read(self.file)?.info)
    }

    /// Decodes the image to RGBA if it can have pixels that are not opaque, and
    /// to RGB otherwise.
    ///
    /// Those are images with an alpha channel, and ones with run lengths that
    /// skip pixels, which are then transparent.
    pub fn decode(&self) -> Result<Image, DecodeError> {
        let header = header::read(self.file)?;
        if header.info.compression != Compression::None {
            let (mut image, is_complete) = self.run_lengths(header)?;
            if is_complete {
                drop_alpha(&mut image);
            }
            Ok(image)
        } else if header.info.masks.is_some_and(|m| m.alpha != 0) {
            self.uncompressed::<4>(header)
        } else {
            self.uncompressed::<3>(header)
        }
    }

    /// Decodes the image to RGBA in any case. Pixels that are missing in a damaged
    /// file are then always transparent.
    pub fn decode_rgba8(&self) -> Result<Image, DecodeError> {
        let header = header::read(self.file)?;
        if header.info.compression != Compression::None {
            Ok(self.run_lengths(header)?.0)
        } else {
            self.uncompressed::<4>(header)
        }
    }

    /// Also tells whether there is a color for every pixel.
    fn run_lengths(&self, header: Header) -> Result<(Image, bool), DecodeError> {
        let Header { info, pixels } = header;
        let size = self.settings.samples(info.width, info.height, 4, 1)?;
        let input = self.input(pixels)?;
        let mut data = vec![0; size];
        let outcome = rle::read(&info, input, data.as_chunks_mut().0);
        let damaged = outcome.error.is_some();
        if let Some(error) = outcome.error.filter(|_| !self.settings.tolerant) {
            return Err(error);
        }
        Ok((image(info, Channels::Rgba, data, damaged), outcome.is_complete))
    }

    /// `N` is the number of bytes per pixel to return.
    fn uncompressed<const N: usize>(&self, header: Header) -> Result<Image, DecodeError> {
        let Header { info, pixels } = header;
        // The size comes first, so that it is what is wrong with a huge image.
        self.settings.samples(info.width, info.height, N, 1)?;
        let pixels = pixels::read::<N>(&info, self.input(pixels)?, &self.settings)?;
        let channels = if N == 4 { Channels::Rgba } else { Channels::Rgb };
        Ok(image(info, channels, pixels.data, pixels.damaged))
    }

    /// The pixels as stored, and whatever follows them.
    fn input(&self, start: usize) -> Result<&'a [u8], DecodeError> {
        self.file.get(start..).filter(|input| !input.is_empty()).ok_or(DecodeError::Truncated)
    }
}

fn image(info: Info, channels: Channels, data: Vec<u8>, damaged: bool) -> Image {
    let icc_profile = match info.color_space {
        Some(ColorSpace::Icc(profile)) => Some(profile),
        _ => None,
    };
    let image = Image::new(info.width, info.height, channels, Samples::U8(data));
    Image { icc_profile, damaged, ..image }
}

/// Turns RGBA into RGB in place.
fn drop_alpha(image: &mut Image) {
    let Samples::U8(data) = &mut image.samples else { return };
    let count = data.len() / 4;
    for i in 0..count {
        data.copy_within(4 * i..4 * i + 3, 3 * i);
    }
    data.truncate(3 * count);
    data.shrink_to_fit();
    image.channels = Channels::Rgb;
}
