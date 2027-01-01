//! TIFF and BigTIFF, which can hold several pages.
//!
//! ```no_run
//! use image_tracer::tiff::TiffFile;
//!
//! let file = std::fs::read("scan.tif")?;
//! let tiff = TiffFile::new(&file)?;
//! for page in 0..tiff.page_count() {
//!     let image = tiff.decode(page)?;
//! }
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! Pages can be compressed with JPEG. This crate has no JPEG decoder, but
//! [`TiffFile::parts`] and [`TiffFile::jpeg_tables`] hand out what such a decoder needs.

mod colors;
pub(crate) mod compression;
mod directory;
mod fax;
pub(crate) mod flate;
mod layout;
mod samples;

use crate::{Channels, DecodeError, Image, Settings};
use directory::{Bytes, Directory};
use layout::Layout;

/// Whether the file starts like a TIFF or BigTIFF file.
pub(crate) fn is_tiff(file: &[u8]) -> bool {
    Bytes::has_mark(file)
}

/// Everything about a page except its pixels.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct Info {
    /// Width in pixels, after the image was turned as the file says.
    pub width: u32,
    /// Height in pixels, after the image was turned as the file says.
    pub height: u32,
    /// What the page is for.
    pub kind: PageKind,
    /// What the samples of a pixel mean.
    pub color: Color,
    /// Bits per sample as stored.
    pub bits_per_sample: u8,
    /// How the samples are stored.
    pub sample_format: SampleFormat,
    /// Samples per pixel as stored. There can be more than the color and alpha need.
    pub samples_per_pixel: u16,
    /// What the file says about alpha.
    pub alpha: Alpha,
    /// How the pixels are compressed.
    pub compression: Compression,
    /// How the stored image has to be turned, as in Exif: from 1, which is not at all,
    /// to 8. The decoder does it.
    pub orientation: u8,
    /// Pixels per inch in width and height.
    pub dpi: Option<(f64, f64)>,
    /// The ICC profile of the colors as stored.
    pub icc_profile: Option<Vec<u8>>,
}

/// What a page is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PageKind {
    /// A picture of its own.
    Full,
    /// A smaller version of another page.
    Reduced,
    /// It tells which pixels of another page are visible.
    Mask,
}

/// What the samples of a pixel mean.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Color {
    /// Gray, where zero is black.
    Gray,
    /// Gray, where zero is white. The decoder inverts it.
    InvertedGray,
    /// Red, green and blue.
    Rgb,
    /// Indices of colors in a palette.
    Palette,
    /// Cyan, magenta, yellow and black. The decoder makes RGB from it with a simple
    /// formula, which does not give the colors of print.
    Cmyk,
    /// Brightness and two differences of color. The decoder makes RGB from it.
    YCbCr,
    /// Another meaning, with its number in the file. It cannot be decoded.
    Other(u16),
}

/// How samples are stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum SampleFormat {
    /// Whole numbers from zero.
    Unsigned,
    /// Whole numbers that can be negative. The smallest becomes zero in the image. If they
    /// have at most 8 bits, they are read as [`Unsigned`](Self::Unsigned), as other
    /// programs do, because files with them are pictures that were labeled wrongly.
    Signed,
    /// Floating point numbers.
    Float,
    /// Another format, with its number in the file. It cannot be decoded.
    Other(u16),
}

/// What a file says about alpha.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Alpha {
    /// There is none.
    None,
    /// There is alpha.
    Straight,
    /// There is alpha, and the colors were multiplied with it. The decoder reverts
    /// that.
    Premultiplied,
}

/// How pixels are compressed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Compression {
    /// Not at all.
    None,
    /// Run lengths for fax machines (CCITT), without marks between the rows.
    FaxRunLengths,
    /// Fax, group 3 (ITU-T T.4).
    FaxGroup3,
    /// Fax, group 4 (ITU-T T.6).
    FaxGroup4,
    /// LZW.
    Lzw,
    /// JPEG in an old and unclear way. It cannot be decoded.
    OldJpeg,
    /// JPEG. It is handed out for a JPEG decoder.
    Jpeg,
    /// Deflate, as in zlib.
    Deflate,
    /// PackBits, which is run lengths of bytes.
    PackBits,
    /// JPEG 2000. It can also be High-Throughput JPEG 2000.
    Jpeg2000,
    /// Another one, with its number in the file. It cannot be decoded.
    Other(u16),
}

/// A strip or a tile of an image, as stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Part<'a> {
    /// Where the part starts in the image, before it is turned.
    pub x: u32,
    /// Where the part starts in the image, before it is turned.
    pub y: u32,
    /// Width in pixels. Tiles can go beyond the image.
    pub width: u32,
    /// Height in pixels. Tiles can go beyond the image.
    pub height: u32,
    /// The only sample of the pixels that is in here, if they are stored apart.
    pub sample: Option<u16>,
    /// The compressed pixels. Empty if they are missing.
    pub data: &'a [u8],
}

/// A TIFF file held in memory.
///
/// The images have samples of 8 bits if the file has at most that many, of 16 bits if it
/// has more, and floating point ones if the file does. Colors of a palette have 8 bits.
/// Samples beyond color and alpha are left out.
pub struct TiffFile<'a> {
    bytes: Bytes<'a>,
    pages: Vec<Directory<'a>>,
    settings: Settings,
}

impl<'a> TiffFile<'a> {
    /// Finds the pages of a file.
    pub fn new(file: &'a [u8]) -> Result<Self, DecodeError> {
        let (bytes, first) = Bytes::new(file)?;
        let pages = Directory::read_all(&bytes, first)?;
        Ok(TiffFile { bytes, pages, settings: Settings::default() })
    }

    /// Sets the most bytes the pixels of an image may take up, as a guard against
    /// files that claim to be huge. The default is 1 GiB. Decoding can need about three
    /// times as much.
    pub fn max_bytes(mut self, max_bytes: usize) -> Self {
        self.settings.max_bytes = max_bytes;
        self
    }

    /// Whether to get what can be got from damaged pages. Pixels that are missing are
    /// zero, which is black or transparent.
    pub fn tolerant(mut self, tolerant: bool) -> Self {
        self.settings.tolerant = tolerant;
        self
    }

    /// The number of pages, which is at least 1. Smaller versions of pages count too.
    pub fn page_count(&self) -> usize {
        self.pages.len()
    }

    /// The first page that is a picture of its own, or else 0.
    pub fn main_page(&self) -> usize {
        self.pages.iter().position(|page| layout::kind(page) == PageKind::Full).unwrap_or(0)
    }

    /// Describes a page. Pages count from 0.
    pub fn info(&self, page: usize) -> Result<Info, DecodeError> {
        Ok(self.layout(page)?.info)
    }

    /// The strips or tiles of a page, as stored. This is for pages with a compression
    /// that [`decode`](Self::decode) does not support, such as JPEG.
    pub fn parts(&self, page: usize) -> Result<Vec<Part<'a>>, DecodeError> {
        let layout = self.layout(page)?;
        // The rest is missing.
        let count = layout.part_count().min(layout.offsets.len() as u64);
        Ok((0..count).map(|i| layout.part(&self.bytes, i)).collect())
    }

    /// The tables that all parts of a page with JPEG compression share, as a JPEG file
    /// without an image. A decoder has to read them before each part.
    pub fn jpeg_tables(&self, page: usize) -> Option<&'a [u8]> {
        self.pages.get(page)?.data(layout::JPEG_TABLES)
    }

    /// Decodes a page. Pages count from 0.
    pub fn decode(&self, page: usize) -> Result<Image, DecodeError> {
        let layout = self.layout(page)?;
        let (samples, damaged) = colors::decode(&layout, &self.bytes, &self.settings)?;
        let info = layout.info;
        let has_alpha = info.alpha != Alpha::None;
        let channels = match (info.color, has_alpha) {
            (Color::Gray | Color::InvertedGray, false) => Channels::Gray,
            (Color::Gray | Color::InvertedGray, true) => Channels::GrayAlpha,
            (_, false) => Channels::Rgb,
            (_, true) => Channels::Rgba,
        };
        // A profile for CMYK does not describe the RGB made from it.
        let icc_profile = info.icc_profile.filter(|_| info.color != Color::Cmyk);
        let image = Image::new(info.width, info.height, channels, samples);
        Ok(Image { icc_profile, damaged, ..image })
    }

    fn layout(&self, page: usize) -> Result<Layout, DecodeError> {
        Layout::read(self.pages.get(page).ok_or(DecodeError::Invalid("no such page"))?)
    }
}
