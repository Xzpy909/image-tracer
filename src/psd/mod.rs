//! PSD and PSB, the files of Photoshop.
//!
//! [`Decoder`] decodes the merged image, which shows all layers together. Photoshop leaves it
//! out if the option for compatibility is off, see [`Info::has_merged_image`]. [`PsdFile`]
//! decodes single layers.

mod layers;

pub use layers::{Layer, LayerKind, Mask, PsdFile};

use crate::tiff::{compression::pack_bits, flate};
use crate::{Channels, DecodeError, Image, Samples, Settings};

pub(crate) fn is_psd(file: &[u8]) -> bool {
    matches!(file, [b'8', b'B', b'P', b'S', 0, 1 | 2, ..])
}

/// Everything about an image except its pixels.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct Info {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// What the channels mean.
    pub color: Color,
    /// Bits per sample: 1, 8 or 16, or 32 for floating point.
    pub bits_per_sample: u8,
    /// The number of channels as stored. Those that are neither colors nor alpha are
    /// selections that were saved or special inks. The decoder leaves them out.
    pub channels: u16,
    /// Whether the merged image has alpha.
    pub has_alpha: bool,
    /// Whether the merged image shows the layers. If not, it is usually white.
    pub has_merged_image: bool,
    /// Pixels per inch in width and height.
    pub dpi: Option<(f64, f64)>,
    /// The ICC profile of the colors as stored.
    pub icc_profile: Option<Vec<u8>>,
}

/// What the channels of a file mean.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Color {
    /// Black or white, with one bit.
    Bitmap,
    /// Gray.
    Gray,
    /// Indices of colors in a palette.
    Palette,
    /// Red, green and blue.
    Rgb,
    /// Cyan, magenta, yellow and black. The decoder makes RGB from it with a simple
    /// formula, which does not give the colors of print.
    Cmyk,
    /// Gray that is printed with special inks. The decoder gives the gray.
    Duotone,
    /// Another meaning, with its number in the file. It cannot be decoded.
    Other(u16),
}

decoder! {
    /// Decodes the merged image of a PSD or PSB file held in memory.
}

struct Header<'a> {
    info: Info,
    /// Files with larger numbers, named PSB.
    is_large: bool,
    palette: &'a [u8],
    transparent_index: Option<u16>,
    layers: Reader<'a>,
    compression: u16,
    pixels: &'a [u8],
}

/// Reads numbers from the start of a slice.
#[derive(Clone, Copy)]
struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, length: usize) -> Result<&'a [u8], DecodeError> {
        let (data, rest) = self.0.split_at_checked(length).ok_or(DecodeError::Truncated)?;
        self.0 = rest;
        Ok(data)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], DecodeError> {
        let (data, rest) = self.0.split_first_chunk().ok_or(DecodeError::Truncated)?;
        self.0 = rest;
        Ok(*data)
    }

    fn u16(&mut self) -> Result<u16, DecodeError> {
        self.array().map(u16::from_be_bytes)
    }

    fn u32(&mut self) -> Result<u32, DecodeError> {
        self.array().map(u32::from_be_bytes)
    }

    /// Data that comes after its length, which has 8 bytes if `is_long`.
    fn section(&mut self, is_long: bool) -> Result<Reader<'a>, DecodeError> {
        let length =
            if is_long { self.array().map(u64::from_be_bytes)? } else { self.u32()? as u64 };
        self.take(usize::try_from(length).map_err(|_| DecodeError::Truncated)?).map(Reader)
    }
}

impl Decoder<'_> {
    /// Reads everything but the pixels.
    pub fn read_info(&self) -> Result<Info, DecodeError> {
        Ok(read_header(self.file)?.info)
    }

    /// Decodes the image.
    pub fn decode(&self) -> Result<Image, DecodeError> {
        let header = read_header(self.file)?;
        let info = &header.info;
        let (colors, channels) = match info.color {
            Color::Bitmap | Color::Gray | Color::Duotone => (1, Channels::Gray),
            Color::Palette => (1, Channels::Rgb),
            Color::Rgb => (3, Channels::Rgb),
            Color::Cmyk => (4, Channels::Rgb),
            Color::Other(9) => return Err(DecodeError::Unsupported("Lab colors")),
            Color::Other(_) => return Err(DecodeError::Unsupported("this kind of color")),
        };
        let channels = match channels {
            Channels::Gray if info.has_alpha => Channels::GrayAlpha,
            _ if info.has_alpha => Channels::Rgba,
            _ => channels,
        };
        let bits = info.bits_per_sample;
        let bytes = bits.div_ceil(8) as usize;
        let count = self.settings.samples(info.width, info.height, channels.count(), bytes)?;
        let has_stored_alpha = info.has_alpha && info.color != Color::Palette;
        let stored_channels = colors + has_stored_alpha as usize;
        if stored_channels > info.channels as usize {
            return Err(DecodeError::Invalid("number of channels"));
        }
        let (stored, damaged) = read_channels(&header, stored_channels, &self.settings)?;

        let pixels = info.width as usize * info.height as usize;
        let samples = match (info.color, bits) {
            (Color::Bitmap, _) => {
                let mut out = Vec::with_capacity(count);
                for row in stored.chunks((info.width as usize).div_ceil(8)) {
                    let bits = row.iter().flat_map(|byte| (0..8).map(move |i| byte << i & 0x80));
                    let bits = bits.take(info.width as usize);
                    out.extend(bits.map(|bit| if bit == 0 { 255 } else { 0 }));
                }
                Samples::U8(out)
            }
            (Color::Palette, _) => {
                let mut out = Vec::with_capacity(count);
                for index in stored {
                    // All reds come first, then all greens, then all blues.
                    out.extend([0, 256, 512].map(|start| header.palette[start + index as usize]));
                    if let Some(transparent) = header.transparent_index {
                        out.push(if index as u16 == transparent { 0 } else { 255 });
                    }
                }
                Samples::U8(out)
            }
            (_, 8) => {
                Samples::U8(arrange(&stored, pixels, (colors, true), |[sample]: [u8; 1]| sample))
            }
            (_, 16) => Samples::U16(arrange(&stored, pixels, (colors, true), u16::from_be_bytes)),
            _ => Samples::F32(arrange(&stored, pixels, (colors, true), f32::from_be_bytes)),
        };
        let image = Image::new(info.width, info.height, channels, samples);
        // A profile for CMYK does not describe the RGB made from it.
        let icc_profile = header.info.icc_profile.filter(|_| header.info.color != Color::Cmyk);
        Ok(Image { damaged, icc_profile, ..image })
    }
}

fn read_header(file: &[u8]) -> Result<Header<'_>, DecodeError> {
    if !is_psd(file) {
        return Err(DecodeError::UnknownFormat);
    }
    let is_large = file[5] == 2;
    let mut data = Reader(&file[6..]);
    data.take(6)?;
    let channels = data.u16()?;
    let (height, width) = (data.u32()?, data.u32()?);
    let (bits, color) = (data.u16()?, data.u16()?);
    if width == 0 || height == 0 {
        return Err(DecodeError::Invalid("image dimensions"));
    }
    if channels == 0 {
        return Err(DecodeError::Invalid("number of channels"));
    }
    let color = match color {
        0 => Color::Bitmap,
        1 => Color::Gray,
        2 => Color::Palette,
        3 => Color::Rgb,
        4 => Color::Cmyk,
        8 => Color::Duotone,
        number => Color::Other(number),
    };
    let is_valid = match color {
        Color::Bitmap => bits == 1,
        Color::Palette => bits == 8,
        _ => matches!(bits, 8 | 16 | 32),
    };
    if !is_valid {
        return Err(DecodeError::Invalid("bits per sample"));
    }
    let palette = data.section(false)?.0;
    if color == Color::Palette && palette.len() < 768 {
        return Err(DecodeError::Invalid("palette"));
    }

    let mut resources = data.section(false)?;
    let (mut dpi, mut icc_profile, mut transparent_index) = (None, None, None);
    let mut has_merged_image = true;
    // Whatever cannot be read here is not needed for the pixels.
    while let Ok(Some((id, contents))) = read_resource(&mut resources) {
        match (id, contents) {
            (1005, [a, b, c, d, _, _, _, _, e, f, g, h, ..]) => {
                let number = |bytes| u32::from_be_bytes(bytes) as f64 / 65536.0;
                dpi = Some((number([*a, *b, *c, *d]), number([*e, *f, *g, *h])));
            }
            (1039, profile) if !profile.is_empty() => icc_profile = Some(profile.to_vec()),
            (1047, &[high, low, ..]) if color == Color::Palette => {
                transparent_index = Some(u16::from_be_bytes([high, low])).filter(|&i| i < 256)
            }
            (1057, [_, _, _, _, has_merged, ..]) => has_merged_image = *has_merged != 0,
            _ => {}
        }
    }

    let layers = data.section(is_large)?;
    let has_alpha = match color {
        Color::Palette => transparent_index.is_some(),
        Color::Bitmap => false,
        _ => {
            let colors = match color {
                Color::Rgb => 3,
                Color::Cmyk => 4,
                _ => 1,
            };
            channels > colors && has_transparency(layers, is_large).unwrap_or(false)
        }
    };
    let compression = data.u16()?;
    let info = Info {
        width,
        height,
        color,
        bits_per_sample: bits as u8,
        channels,
        has_alpha,
        has_merged_image,
        dpi,
        icc_profile,
    };
    let pixels = data.0;
    Ok(Header { info, is_large, palette, transparent_index, layers, compression, pixels })
}

/// Reads the number of a resource and its data, or `None` at the end.
fn read_resource<'a>(data: &mut Reader<'a>) -> Result<Option<(u16, &'a [u8])>, DecodeError> {
    if data.0.is_empty() {
        return Ok(None);
    }
    data.take(4)?;
    let id = data.u16()?;
    // The name comes after its length. Both together are an even number of bytes, and so is
    // the data.
    let [length] = data.array()?;
    data.take(length as usize | 1)?;
    let contents = data.section(false)?.0;
    if contents.len() % 2 == 1 {
        let _ = data.take(1);
    }
    Ok(Some((id, contents)))
}

/// Whether the first channel after the colors is the alpha of the merged image. If not, it is
/// a selection that was saved. The section with the layers says it.
fn has_transparency(mut data: Reader, is_large: bool) -> Result<bool, DecodeError> {
    let is_negative = |mut layers: Reader| Ok(layers.u16()? as i16 <= -1);
    let layers = data.section(is_large)?;
    if !layers.0.is_empty() {
        return is_negative(layers);
    }
    // Files with more than 8 bits have the layers in one of the parts that follow.
    data.section(false)?;
    for block in blocks(data, is_large) {
        match block? {
            (b"Mt16" | b"Mt32" | b"Mtrn", _) => return Ok(true),
            (b"Lr16" | b"Lr32" | b"Layr", contents) => return is_negative(contents),
            _ => {}
        }
    }
    Ok(false)
}

type Block<'a> = Result<(&'a [u8; 4], Reader<'a>), DecodeError>;

/// Splits data into parts that have a name. The last one is an error if the data is damaged.
fn blocks(mut data: Reader<'_>, is_large: bool) -> impl Iterator<Item = Block<'_>> {
    std::iter::from_fn(move || {
        if data.0.is_empty() {
            return None;
        }
        let mut read = || {
            let key = data.take(8)?.last_chunk::<4>().ok_or(DecodeError::Truncated)?;
            let is_long = is_large
                && matches!(
                    key,
                    b"LMsk"
                        | b"Lr16"
                        | b"Lr32"
                        | b"Layr"
                        | b"Mt16"
                        | b"Mt32"
                        | b"Mtrn"
                        | b"Alph"
                        | b"FMsk"
                        | b"lnk2"
                        | b"FEid"
                        | b"FXid"
                        | b"PxSD"
                );
            let contents = data.section(is_long)?;
            // The length is rounded up to a multiple of four, which not all programs count.
            let padding = data.0.iter().take(3).take_while(|&&byte| byte == 0).count();
            data.take(padding)?;
            Ok((key, contents))
        };
        let block = read();
        if block.is_err() {
            data.0 = &[];
        }
        Some(block)
    })
}

/// Returns the first channels, one after the other, and whether some of it is missing.
fn read_channels(
    header: &Header,
    channels: usize,
    settings: &Settings,
) -> Result<(Vec<u8>, bool), DecodeError> {
    let info = &header.info;
    let (width, height) = (info.width as usize, info.height as usize);
    let bits = info.bits_per_sample as usize;
    decompress(
        Reader(header.pixels),
        header.compression,
        ((width * bits).div_ceil(8), bits),
        (height * channels, height * info.channels as usize),
        header.is_large,
        settings,
    )
}

/// Decompresses rows, and tells whether some of them are missing. `stored_rows` counts those
/// that are not needed too.
fn decompress(
    mut data: Reader,
    compression: u16,
    (row_length, bits): (usize, usize),
    (rows, stored_rows): (usize, usize),
    is_large: bool,
    settings: &Settings,
) -> Result<(Vec<u8>, bool), DecodeError> {
    let length = row_length * rows;

    // Two bytes stand for up to 128, and with Deflate for up to about 2000.
    let smallest = match compression {
        0 => length,
        1 => stored_rows * 2,
        _ => length / 1100,
    };
    let is_short = data.0.len() < smallest;
    settings.check(if is_short { Err(DecodeError::Truncated) } else { Ok(()) })?;

    let (mut out, is_complete) = match compression {
        0 => (data.0[..length.min(data.0.len())].to_vec(), !is_short),
        1 => {
            // The lengths of the rows of all channels come first.
            let size = if is_large { 4 } else { 2 };
            let table_length = stored_rows * size;
            let table = data.take(table_length.min(data.0.len()))?;
            let mut out = Vec::with_capacity(length);
            let mut is_complete = true;
            for entry in table.chunks_exact(size).take(rows) {
                let stored = entry.iter().fold(0, |sum, &byte| sum << 8 | byte as usize);
                let row = data.take(stored.min(data.0.len()))?;
                let end = out.len() + row_length;
                out.extend(pack_bits(row, row_length));
                is_complete &= out.len() == end;
                out.resize(end, 0);
            }
            is_complete &= out.len() == length;
            (out, is_complete)
        }
        2 | 3 => {
            let mut out = flate::decode(data.0, length);
            let is_complete = out.len() == length;
            if compression == 3 {
                out.chunks_mut(row_length).for_each(|row| revert_prediction(row, bits));
            }
            (out, is_complete)
        }
        _ => return Err(DecodeError::Unsupported("this compression")),
    };
    out.resize(length, 0);
    let result = if is_complete { Ok(()) } else { Err(DecodeError::Truncated) };
    Ok((out, settings.check(result)?))
}

/// Each sample was stored as the difference to the one before it.
fn revert_prediction(row: &mut [u8], bits: usize) {
    if bits == 16 {
        let mut last = 0u16;
        for sample in row.as_chunks_mut().0 {
            last = last.wrapping_add(u16::from_be_bytes(*sample));
            *sample = last.to_be_bytes();
        }
        return;
    }
    let mut last = 0u8;
    for byte in row.iter_mut() {
        last = last.wrapping_add(*byte);
        *byte = last;
    }
    if bits == 32 {
        // The first bytes of all samples come first, then the second ones, and so on.
        let parts = row.to_vec();
        let count = row.len() / 4;
        for (i, sample) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            *sample = std::array::from_fn(|part| parts[part * count + i]);
        }
    }
}

/// Makes pixels from gray, RGB or CMYK, by the number of `colors`, and alpha if there is more.
/// `is_on_white` tells whether transparent colors were put on white, which this reverts.
fn arrange<T: Sample, const N: usize>(
    stored: &[u8],
    pixels: usize,
    (colors, is_on_white): (usize, bool),
    convert: impl Fn([u8; N]) -> T,
) -> Vec<T> {
    let stored = stored.as_chunks().0;
    let channels = stored.len() / pixels;
    let is_cmyk = colors == 4;
    let mut out = Vec::with_capacity(pixels * (channels - is_cmyk as usize));
    let mut pixel = [T::MAX; 5];
    for i in 0..pixels {
        for (channel, sample) in pixel[..channels].iter_mut().enumerate() {
            *sample = convert(stored[channel * pixels + i]);
        }
        let (colors, alpha) = pixel[..channels].split_at_mut(colors);
        if let ([alpha], true) = (&*alpha, is_on_white && !is_cmyk) {
            colors.iter_mut().for_each(|color| *color = color.without_white(*alpha));
        }
        if let ([c, m, y, k], true) = (&*colors, is_cmyk) {
            // The most is no ink.
            out.extend([c, m, y].map(|&ink| ink.times(*k)));
        } else {
            out.extend_from_slice(colors);
        }
        out.extend_from_slice(alpha);
    }
    out
}

trait Sample: Copy {
    const MAX: Self;
    /// Photoshop puts transparent images on white before it stores their colors. This gives
    /// the colors without it. Other programs do it for gray and RGB, but not for CMYK.
    fn without_white(self, alpha: Self) -> Self;
    fn times(self, other: Self) -> Self;
}

macro_rules! whole_sample {
    ($type:ty) => {
        impl Sample for $type {
            const MAX: Self = <$type>::MAX;

            fn without_white(self, alpha: Self) -> Self {
                let max = Self::MAX as u64;
                let (color, alpha) = (self as u64, alpha as u64);
                if alpha == 0 {
                    return self;
                }
                let color = (color + alpha).saturating_sub(max);
                ((color * max + alpha / 2) / alpha).min(max) as Self
            }

            fn times(self, other: Self) -> Self {
                let max = Self::MAX as u64;
                ((self as u64 * other as u64 + max / 2) / max) as Self
            }
        }
    };
}

whole_sample!(u8);
whole_sample!(u16);

impl Sample for f32 {
    const MAX: Self = 1.0;

    fn without_white(self, alpha: Self) -> Self {
        if alpha > 0.0 {
            (self - 1.0 + alpha) / alpha
        } else {
            self
        }
    }

    fn times(self, other: Self) -> Self {
        self * other
    }
}
