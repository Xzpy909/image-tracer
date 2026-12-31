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
//! - [`dds`] for DDS, the textures of games
//! - [`exr`] for OpenEXR, with all parts
//! - [`farbfeld`] for farbfeld
//! - [`hdr`] for the HDR format of Radiance
//! - [`ico`] for ICO and CUR, the icons and cursors of Windows
//! - [`jpeg2000`] for JPEG 2000: JP2 files and codestreams
//! - [`pcx`] for PCX and DCX
//! - [`pnm`] for PBM, PGM, PPM, PAM and PFM
//! - [`psd`] for PSD and PSB, the files of Photoshop, with all layers
//! - [`qoi`] for QOI
//! - [`sgi`] for the images of Silicon Graphics
//! - [`sun`] for Sun Raster
//! - [`tga`] for TGA, also known as Targa
//! - [`tiff`] for TIFF and BigTIFF, with all pages
//!
//! All of them give an [`Image`]. Their decoders work the same way: `read_info`
//! describes the file without decoding it, `max_bytes` limits the size of an
//! image, and `tolerant` gets what can be got from damaged files. Files with
//! several images, such as icons, TIFF, OpenEXR and PSD, have a type for the file
//! instead.
//!
//! Damaged files give a [`DecodeError`], and never a panic. Pixels are never color
//! managed.

/// Makes the type `Decoder` of a format, with what all of them have in common.
macro_rules! decoder {
    ($(#[$attribute:meta])*) => {
        $(#[$attribute])*
        #[derive(Clone, Debug)]
        pub struct Decoder<'a> {
            file: &'a [u8],
            settings: crate::Settings,
        }

        impl<'a> Decoder<'a> {
            /// A decoder for the given file contents. Nothing is read yet.
            pub fn new(file: &'a [u8]) -> Self {
                Decoder { file, settings: crate::Settings::default() }
            }

            /// Sets the most bytes the pixels of an image may take up, as a guard against
            /// files that claim to be huge. The default is 1 GiB. Decoding can need up to
            /// three times as much.
            pub fn max_bytes(mut self, max_bytes: usize) -> Self {
                self.settings.max_bytes = max_bytes;
                self
            }

            /// Whether to get what can be got from damaged files. Pixels that are missing
            /// are zero, which is black or transparent.
            pub fn tolerant(mut self, tolerant: bool) -> Self {
                self.settings.tolerant = tolerant;
                self
            }
        }
    };
}

pub mod bmp;
pub mod dds;
pub mod exr;
pub mod farbfeld;
pub mod hdr;
pub mod ico;
pub mod jpeg2000;
pub mod pcx;
pub mod pnm;
pub mod psd;
pub mod qoi;
pub mod sgi;
pub mod sun;
pub mod tga;
pub mod tiff;

mod decoder;
mod error;
mod float;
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

    /// Whether there was damage. It is an error, unless the decoder is tolerant.
    fn check(&self, result: Result<(), DecodeError>) -> Result<bool, DecodeError> {
        match result {
            Err(error) if !self.tolerant => Err(error),
            result => Ok(result.is_err()),
        }
    }
}
