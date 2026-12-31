//! Image decoders in Rust, with no dependencies and no unsafe code.
//!
//! ```no_run
//! let file = std::fs::read("picture.bmp")?;
//! let image = image_tracer::decode(&file)?;
//! let (width, height, rgba) = (image.width, image.height, image.to_rgba8());
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! [`decode`] and [`Decoder`] find out which format a file has. Each format also
//! has a module of its own, which tells more about a file:
//!
//! - [`bmp`] for BMP, with an encoder
//! - [`ico`] for ICO and CUR, the icons and cursors of Windows
//! - [`jpeg2000`] for JPEG 2000: JP2 files and codestreams
//! - [`pnm`] for PBM, PGM, PPM, PAM and PFM
//! - [`tga`] for TGA, also known as Targa
//! - [`tiff`] for TIFF and BigTIFF, with all pages
//!
//! All of them give an [`Image`]. Their decoders work the same way: `read_info`
//! describes the file without decoding it, `max_bytes` limits the size of an
//! image, and `tolerant` gets what can be got from damaged files. Files with
//! several images, such as icons and TIFF, have a type for the file instead.
//!
//! Damaged files give a [`DecodeError`], and never a panic. Pixels are never color
//! managed.

pub mod bmp;
pub mod ico;
pub mod jpeg2000;
pub mod pnm;
pub mod tga;
pub mod tiff;

mod decoder;
mod error;
mod image;

pub use decoder::{decode, Decoder, Format};
pub use error::{DecodeError, EncodeError};
pub use image::{Channels, Image, Samples};

/// What all decoders let the caller choose.
#[derive(Clone, Copy, Debug)]
struct Settings {
    max_bytes: usize,
    tolerant: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { max_bytes: 1 << 30, tolerant: false }
    }
}

impl Settings {
    /// The number of samples of an image whose pixels take up `bytes_per_pixel`
    /// bytes in memory, if that is within the limit.
    fn samples(
        &self,
        width: u32,
        height: u32,
        channels: usize,
        bytes_per_sample: usize,
    ) -> Result<usize, DecodeError> {
        let samples = width as u128 * height as u128 * channels as u128;
        if samples * bytes_per_sample as u128 > self.max_bytes as u128 {
            return Err(DecodeError::TooLarge);
        }
        usize::try_from(samples).map_err(|_| DecodeError::TooLarge)
    }
}
