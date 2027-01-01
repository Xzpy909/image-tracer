//! OpenEXR, for light that is much brighter than white, as in films.
//!
//! ```no_run
//! use image_tracer::exr::ExrFile;
//!
//! let file = std::fs::read("render.exr")?;
//! let exr = ExrFile::new(&file)?;
//! for part in 0..exr.part_count() {
//!     let image = exr.decode(part)?;
//! }
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! The samples are linear light, as floating point numbers.

mod compression;
mod dwa;
mod header;
mod htj2k;
mod pixels;
mod piz;

use crate::{DecodeError, Image, Settings};
use header::Header;

pub(crate) fn is_exr(file: &[u8]) -> bool {
    header::is_exr(file)
}

/// Everything about a part except its pixels.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Info {
    /// The name of the part, which is empty in files with only one.
    pub name: String,
    /// The names of the channels, such as `R` or `light.R`.
    pub channels: Vec<String>,
    /// The area that has pixels. The image has its size.
    pub data_window: Window,
    /// The area to show. It can be smaller or larger than the one with pixels.
    pub display_window: Window,
    /// How the pixels are compressed.
    pub compression: Compression,
    /// Whether the pixels are stored in tiles. There can also be smaller versions of the
    /// image, which are not read.
    pub is_tiled: bool,
    /// Whether pixels can have several samples in different depths. They cannot be decoded.
    pub is_deep: bool,
}

/// An area in the coordinates that all parts share.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Window {
    /// The first column.
    pub x: i32,
    /// The first row.
    pub y: i32,
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
}

/// How pixels are compressed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Compression {
    /// Not at all.
    None,
    /// Run lengths of bytes.
    RunLengths,
    /// Deflate for each row (ZIPS).
    DeflateRows,
    /// Deflate for 16 rows (ZIP).
    Deflate,
    /// A wavelet without loss.
    Piz,
    /// Deflate, after floating point numbers were cut to 24 bits.
    Pxr24,
    /// Blocks of 4x4 pixels with loss.
    B44,
    /// The same, with shorter blocks where all pixels are the same.
    B44a,
    /// The discrete cosine transform for colors, in chunks of 32 rows.
    Dwaa,
    /// The same, in chunks of 256 rows.
    Dwab,
    /// High-Throughput JPEG 2000 without loss, in chunks of 256 rows.
    Htj2k256,
    /// The same, in chunks of 32 rows.
    Htj2k32,
    /// High-Throughput JPEG 2000, with loss for red, green and blue, in chunks of 256 rows.
    Lj2k,
    /// Another one, with its number in the file. It cannot be decoded.
    Other(u8),
}

impl Compression {
    fn new(number: u8) -> Self {
        match number {
            0 => Compression::None,
            1 => Compression::RunLengths,
            2 => Compression::DeflateRows,
            3 => Compression::Deflate,
            4 => Compression::Piz,
            5 => Compression::Pxr24,
            6 => Compression::B44,
            7 => Compression::B44a,
            8 => Compression::Dwaa,
            9 => Compression::Dwab,
            10 => Compression::Htj2k256,
            11 => Compression::Htj2k32,
            12 => Compression::Lj2k,
            _ => Compression::Other(number),
        }
    }

    /// How many rows are compressed together.
    fn rows(self) -> u32 {
        match self {
            Compression::Deflate | Compression::Pxr24 => 16,
            Compression::Piz
            | Compression::B44
            | Compression::B44a
            | Compression::Dwaa
            | Compression::Htj2k32 => 32,
            Compression::Dwab | Compression::Htj2k256 | Compression::Lj2k => 256,
            _ => 1,
        }
    }
}

/// An OpenEXR file held in memory.
///
/// Of the channels, the image has `R`, `G`, `B` and `A`, or `Y` for gray. If there are none of
/// these, it has the first ones with such names in a layer, such as `light.R`, or else the
/// first channel as gray. Files with `Y`, `RY` and `BY` become RGB.
///
/// Colors in OpenEXR were multiplied with alpha. The decoder reverts that, except where alpha
/// is zero.
pub struct ExrFile<'a> {
    file: &'a [u8],
    parts: Vec<Header>,
    has_parts: bool,
    settings: Settings,
}

impl<'a> ExrFile<'a> {
    /// Reads the headers of all parts.
    pub fn new(file: &'a [u8]) -> Result<Self, DecodeError> {
        let (parts, has_parts) = header::read(file)?;
        Ok(ExrFile { file, parts, has_parts, settings: Settings::default() })
    }

    /// Sets the most bytes the pixels of an image may take up, as a guard against files that
    /// claim to be huge. The default is 1 GiB.
    pub fn max_bytes(mut self, max_bytes: usize) -> Self {
        self.settings.max_bytes = max_bytes;
        self
    }

    /// Whether to get what can be got from damaged files, and from those that were not
    /// written to their end. Pixels that are missing are zero, which is black or
    /// transparent.
    pub fn tolerant(mut self, tolerant: bool) -> Self {
        self.settings.tolerant = tolerant;
        self
    }

    /// The number of parts, which is at least 1. Each is an image of its own.
    pub fn part_count(&self) -> usize {
        self.parts.len()
    }

    /// The first part that can be decoded, or else 0.
    pub fn main_part(&self) -> usize {
        self.parts.iter().position(|part| !part.is_deep).unwrap_or(0)
    }

    /// Describes a part. Parts count from 0.
    pub fn info(&self, part: usize) -> Result<Info, DecodeError> {
        let header = self.part(part)?;
        Ok(Info {
            name: header.name.clone(),
            channels: header.channels.iter().map(|channel| channel.name.clone()).collect(),
            data_window: header.data_window,
            display_window: header.display_window,
            compression: header.compression,
            is_tiled: header.tiles.is_some(),
            is_deep: header.is_deep,
        })
    }

    /// Decodes a part. Parts count from 0.
    pub fn decode(&self, part: usize) -> Result<Image, DecodeError> {
        pixels::decode(self.file, self.part(part)?, self.has_parts.then_some(part), &self.settings)
    }

    fn part(&self, part: usize) -> Result<&Header, DecodeError> {
        self.parts.get(part).ok_or(DecodeError::Invalid("no such part"))
    }
}
