//! JPEG 2000: JP2 files, and codestreams without a file around them (J2K). Both can also have
//! High-Throughput JPEG 2000 (JPH).
//!
//! ```no_run
//! use image_tracer::jpeg2000;
//!
//! let file = std::fs::read("picture.jp2")?;
//! let image = jpeg2000::Decoder::new(&file).decode()?;
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! Of JPX files, which are JP2 files with more in them, this decodes the first image.

mod block;
mod boxes;
mod codestream;
mod colors;
mod fast;
mod fast_codes;
mod layout;
mod mq;
mod packet;
mod pixels;
mod wavelet;

use crate::{DecodeError, Image, Settings};
use boxes::Header;
use codestream::Codestream;
use colors::Meaning;

/// Whether the file starts like JP2 or like a codestream.
pub(crate) fn is_jpeg2000(file: &[u8]) -> bool {
    boxes::is_jp2(file) || codestream::is_codestream(file)
}

/// Everything about an image except its pixels.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Info {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// What the components mean. Codestreams without a file around them do not say it, so
    /// it is guessed for them.
    pub color: Color,
    /// What the file says about alpha.
    pub alpha: Alpha,
    /// The bits per sample of each component as stored, before a palette is applied.
    pub bits_per_component: Vec<u8>,
    /// Whether the components are indices of colors in a palette.
    pub has_palette: bool,
    /// Whether the wavelet has no loss. The image can have lost something in other ways.
    pub reversible: bool,
    /// The ICC profile of the colors as stored.
    pub icc_profile: Option<Vec<u8>>,
}

/// What the components of an image mean.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Color {
    /// Gray.
    Gray,
    /// Red, green and blue.
    Rgb,
    /// Brightness and two differences of color (sYCC). The decoder makes RGB from it.
    YCbCr,
    /// Cyan, magenta, yellow and black. The decoder makes RGB from it with a simple
    /// formula, which does not give the colors of print.
    Cmyk,
    /// Another color space, with its number in the file. It cannot be decoded.
    Other(u32),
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

/// Decodes a JPEG 2000 file held in memory.
///
/// The images have samples of 8 bits if the file has at most that many, or else of 16
/// bits. Components that are stored smaller are enlarged without smoothing.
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

    /// Sets the most bytes the pixels of an image may take up, as a guard against files
    /// that claim to be huge. The default is 1 GiB. Decoding can need about ten times as
    /// much if the image has only one tile.
    pub fn max_bytes(mut self, max_bytes: usize) -> Self {
        self.settings.max_bytes = max_bytes;
        self
    }

    /// Whether to get what can be got from damaged files. A part that is missing can make
    /// the image blurred there. Tiles that are missing are zero, which is black or
    /// transparent.
    pub fn tolerant(mut self, tolerant: bool) -> Self {
        self.settings.tolerant = tolerant;
        self
    }

    /// Reads everything but the pixels.
    pub fn read_info(&self) -> Result<Info, DecodeError> {
        let (header, stream) = self.read()?;
        let components = &stream.size.components;
        let meaning = Meaning::new(&header, &stream.size)?;
        let (width, height) = size(&meaning, &stream)?;
        Ok(Info {
            width,
            height,
            color: meaning.color,
            alpha: meaning.alpha,
            bits_per_component: components.iter().map(|component| component.bits).collect(),
            has_palette: header.palette.is_some(),
            reversible: stream.parameters.component(0)?.0.reversible,
            icc_profile: header.icc_profile.map(<[u8]>::to_vec),
        })
    }

    /// Decodes the image.
    pub fn decode(&self) -> Result<Image, DecodeError> {
        let (header, stream) = self.read()?;
        let meaning = Meaning::new(&header, &stream.size)?;
        if let Color::Other(_) = meaning.color {
            return Err(DecodeError::Unsupported("this kind of color"));
        }
        // These are mostly floating point numbers.
        if stream.parameters.components.iter().any(|component| component.curve.is_some()) {
            return Err(DecodeError::Unsupported("samples with a curve"));
        }
        let (width, height) = size(&meaning, &stream)?;
        let (channels, is_deep) = meaning.output(&stream.size.components);
        self.settings.samples(width, height, channels.count(), 1 + is_deep as usize)?;
        let is_used = |i: usize| meaning.sources.iter().any(|source| source.component == i);
        let (planes, damaged) = pixels::decode(&stream, is_used, &self.settings)?;
        let samples = meaning.convert(&stream.size, &planes);
        let image = Image::new(width, height, channels, samples);
        // A profile for CMYK does not describe the RGB made from it.
        let icc_profile = header.icc_profile.filter(|_| meaning.color != Color::Cmyk);
        Ok(Image { damaged, icc_profile: icc_profile.map(<[u8]>::to_vec), ..image })
    }

    fn read(&self) -> Result<(Header<'a>, Codestream<'a>), DecodeError> {
        let (header, stream) = if boxes::is_jp2(self.file) {
            boxes::read(self.file)?
        } else {
            (Header::default(), self.file)
        };
        Ok((header, Codestream::new(stream)?))
    }
}

/// The components of a JPEG 2000 file inside another format, which says what they mean.
pub(crate) struct Components {
    pub width: usize,
    pub height: usize,
    /// Whether the first three were stored as brightness and differences of color. They are
    /// red, green and blue here.
    pub mixes_colors: bool,
    pub damaged: bool,
    area: wavelet::Area,
    pixel: (u32, u32),
    samples: Vec<Option<pixels::Samples>>,
}

impl Components {
    /// Decodes the first `count` components, which can have up to `size` pixels.
    pub fn decode(
        file: &[u8],
        count: usize,
        size: (u32, u32),
        settings: &Settings,
    ) -> Result<Self, DecodeError> {
        let decoder = Decoder { file, settings: *settings };
        let (_, stream) = decoder.read()?;
        let used = stream.size.components.get(..count);
        let used = used.ok_or(DecodeError::Invalid("number of components"))?;
        let pixel = |step: fn(&codestream::Component) -> u32| used.iter().map(step).min();
        let pixel = (pixel(|c| c.dx).unwrap_or(1), pixel(|c| c.dy).unwrap_or(1));
        let area = stream.size.area.divide(pixel.0, pixel.1);
        if area.is_empty() || area.x1 - area.x0 > size.0 || area.y1 - area.y0 > size.1 {
            return Err(DecodeError::Invalid("size of JPEG 2000 data"));
        }
        let (samples, damaged) = pixels::decode(&stream, |i| i < count, settings)?;
        let mixes_colors = stream.parameters.mixes_colors;
        let (width, height) = (area.width(), area.height());
        Ok(Components { width, height, mixes_colors, damaged, area, pixel, samples })
    }

    /// A row of a component, with numbers as they were before compression. Smaller components are
    /// enlarged.
    pub fn row(&self, component: usize, y: usize) -> impl Iterator<Item = i64> + '_ {
        let samples = self.samples[component].as_ref();
        samples.into_iter().flat_map(move |samples| {
            let smallest = samples.component.smallest();
            samples.row(y, self.area, self.pixel).map(move |value| value as i64 + smallest)
        })
    }

    /// The width and height of a component as stored.
    pub fn size(&self, component: usize) -> (usize, usize) {
        let samples = self.samples[component].as_ref();
        samples.map_or((0, 0), |samples| (samples.area.width(), samples.area.height()))
    }

    /// A row of a component as stored.
    pub fn stored_row(&self, component: usize, y: usize) -> impl Iterator<Item = i64> + '_ {
        self.samples[component].iter().flat_map(move |samples| {
            let smallest = samples.component.smallest();
            let row = samples.values.chunks_exact(samples.area.width()).nth(y);
            row.into_iter().flatten().map(move |&value| value as i64 + smallest)
        })
    }
}

/// Width and height in pixels.
fn size(meaning: &Meaning, stream: &Codestream) -> Result<(u32, u32), DecodeError> {
    let (dx, dy) = meaning.pixel(&stream.size.components);
    let area = stream.size.area.divide(dx, dy);
    // Large components can have no sample in a small image.
    if area.is_empty() {
        return Err(DecodeError::Invalid("image dimensions"));
    }
    Ok((area.x1 - area.x0, area.y1 - area.y0))
}
