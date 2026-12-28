//! TGA, also known as Targa.
//!
//! ```no_run
//! use image_tracer::tga;
//!
//! let file = std::fs::read("picture.tga")?;
//! let image = tga::Decoder::new(&file).decode()?;
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! Older files have nothing in them that says that they are TGA. This decoder takes
//! anything whose first bytes make sense as a TGA header, so ask it only about files
//! that are expected to be TGA.

use crate::{Channels, DecodeError, Image, Samples, Settings};

const HEADER: usize = 18;
const FOOTER: usize = 26;

/// Whether the file ends with the mark of version 2 of the format.
pub(crate) fn has_footer(file: &[u8]) -> bool {
    file.len() >= HEADER + FOOTER && file.ends_with(b"TRUEVISION-XFILE.\0")
}

/// Everything about an image except its pixels.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Info {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// What the pixels are made of.
    pub kind: Kind,
    /// Bits per pixel as stored: 8, 15, 16, 24 or 32.
    pub bits_per_pixel: u8,
    /// Whether the pixels are compressed with run lengths.
    pub run_lengths: bool,
    /// What the file says about alpha.
    pub alpha: Alpha,
    /// A short text or other data that programs can store, usually empty.
    pub id: Vec<u8>,
}

/// What the pixels of a file are made of.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Kind {
    /// Indices of colors in a palette.
    Palette,
    /// Red, green and blue, and maybe alpha.
    Color,
    /// Gray, and maybe alpha.
    Gray,
}

/// What a file says about alpha.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Alpha {
    /// There is none, or the bits for it have no meaning.
    None,
    /// There is alpha. If it is zero in the whole image, it was not meant, and the
    /// image is opaque.
    Straight,
    /// There is alpha, and the colors were multiplied with it. The decoder reverts
    /// that.
    Premultiplied,
}

/// Decodes a TGA held in memory.
///
/// Images have 8 bits per sample. Indices without a color in the palette are black.
#[derive(Clone, Debug)]
pub struct Decoder<'a> {
    file: &'a [u8],
    settings: Settings,
}

struct Header<'a> {
    info: Info,
    /// Colors by index, or empty.
    palette: Vec<[u8; 4]>,
    /// The pixels as stored, and whatever follows them.
    pixels: &'a [u8],
    right_to_left: bool,
    top_down: bool,
    /// How many passes the rows are stored in, usually 1.
    passes: usize,
}

impl<'a> Decoder<'a> {
    /// A decoder for the given file contents. Nothing is read yet.
    pub fn new(file: &'a [u8]) -> Self {
        Decoder { file, settings: Settings::default() }
    }

    /// Sets the most bytes the pixels of an image may take up, as a guard
    /// against files that claim to be huge. The default is 1 GiB. Images with run
    /// lengths need up to twice as much while they are decoded.
    pub fn max_bytes(mut self, max_bytes: usize) -> Self {
        self.settings.max_bytes = max_bytes;
        self
    }

    /// Whether to get what can be got from files that end too early. Pixels that are
    /// missing are zero, which is black or transparent.
    pub fn tolerant(mut self, tolerant: bool) -> Self {
        self.settings.tolerant = tolerant;
        self
    }

    /// Reads everything but the pixels.
    pub fn read_info(&self) -> Result<Info, DecodeError> {
        Ok(read_header(self.file)?.info)
    }

    /// Decodes the image.
    pub fn decode(&self) -> Result<Image, DecodeError> {
        let header = read_header(self.file)?;
        let info = &header.info;
        let has_alpha = info.alpha != Alpha::None;
        let bytes = info.bits_per_pixel.div_ceil(8) as usize;
        let color = |p: &[u8]| header.palette.get(index(p)).copied().unwrap_or([0, 0, 0, 255]);
        match (info.kind, has_alpha) {
            (Kind::Gray, false) => self.read(&header, bytes, Channels::Gray, |p| [p[0]]),
            (Kind::Gray, true) => self.read(&header, bytes, Channels::GrayAlpha, |p| [p[0], p[1]]),
            (Kind::Color, false) => self.read(&header, bytes, Channels::Rgb, |p| {
                let [r, g, b, _] = unpack(p);
                [r, g, b]
            }),
            (Kind::Color, true) => self.read(&header, bytes, Channels::Rgba, unpack),
            (Kind::Palette, false) => self.read(&header, bytes, Channels::Rgb, |p| {
                let [r, g, b, _] = color(p);
                [r, g, b]
            }),
            (Kind::Palette, true) => self.read(&header, bytes, Channels::Rgba, color),
        }
    }

    /// `bytes` is the length of a pixel in the file, and `N` the number of channels.
    fn read<const N: usize>(
        &self,
        header: &Header,
        bytes: usize,
        channels: Channels,
        convert: impl Fn(&[u8]) -> [u8; N],
    ) -> Result<Image, DecodeError> {
        let info = &header.info;
        let (width, height) = (info.width as usize, info.height as usize);
        let size = self.settings.samples(info.width, info.height, N, 1)?;
        let count = width * height;
        let unpacked;
        let stored = if info.run_lengths {
            // A packet has at least two bytes and at most 128 pixels.
            if header.pixels.len().div_ceil(2) < count.div_ceil(128) && !self.settings.tolerant {
                return Err(DecodeError::Truncated);
            }
            unpacked = read_run_lengths(header.pixels, bytes, count);
            &unpacked[..]
        } else {
            header.pixels
        };
        let found = (stored.len() / bytes).min(count);
        let damaged = found < count;
        if damaged && !self.settings.tolerant {
            return Err(DecodeError::Truncated);
        }

        let mut data = vec![0; size];
        let out = data.as_chunks_mut::<N>().0;
        let rows = (0..header.passes).flat_map(|first| (first..height).step_by(header.passes));
        let mut alpha_seen = 0;
        for (y, row) in rows.zip(stored[..found * bytes].chunks(width * bytes)) {
            let y = if header.top_down { y } else { height - 1 - y };
            let to = &mut out[y * width..][..width];
            for (to, pixel) in to.iter_mut().zip(row.chunks_exact(bytes)) {
                *to = convert(pixel);
                alpha_seen |= to[N - 1];
            }
            if header.right_to_left {
                to.reverse();
            }
        }
        if channels.has_alpha() && alpha_seen == 0 && !damaged {
            out.iter_mut().for_each(|pixel| pixel[N - 1] = 255);
        } else if info.alpha == Alpha::Premultiplied {
            for pixel in out.iter_mut() {
                let alpha = pixel[N - 1] as u32;
                for sample in &mut pixel[..N - 1] {
                    let straight = (*sample as u32 * 255 + alpha / 2).checked_div(alpha);
                    *sample = straight.unwrap_or(0).min(255) as u8;
                }
            }
        }
        let image = Image::new(info.width, info.height, channels, Samples::U8(data));
        Ok(Image { damaged, ..image })
    }
}

fn read_header(file: &[u8]) -> Result<Header<'_>, DecodeError> {
    let Some((header, rest)) = file.split_first_chunk::<HEADER>() else {
        return Err(DecodeError::Truncated);
    };
    let u16_at = |at: usize| u16::from_le_bytes([header[at], header[at + 1]]);
    let (id_length, has_palette, kind) = (header[0] as usize, header[1], header[2]);
    if has_palette > 1 {
        return Err(DecodeError::UnknownFormat);
    }
    let run_lengths = kind & 8 != 0;
    let kind = match kind {
        1 | 9 => Kind::Palette,
        2 | 10 => Kind::Color,
        3 | 11 => Kind::Gray,
        0 => return Err(DecodeError::Invalid("no image")),
        32 | 33 => return Err(DecodeError::Unsupported("Huffman compression")),
        _ => return Err(DecodeError::UnknownFormat),
    };
    let (width, height) = (u16_at(12) as u32, u16_at(14) as u32);
    if width == 0 || height == 0 {
        return Err(DecodeError::Invalid("image dimensions"));
    }
    let (bits_per_pixel, descriptor) = (header[16], header[17]);
    let allowed: &[u8] = match kind {
        Kind::Palette => &[8, 15, 16],
        Kind::Color => &[15, 16, 24, 32],
        Kind::Gray => &[8, 16],
    };
    if !allowed.contains(&bits_per_pixel) {
        return Err(DecodeError::Invalid("bits per pixel"));
    }

    let id = rest.get(..id_length).ok_or(DecodeError::Truncated)?;
    let (first, count, color_bits) = (u16_at(3) as usize, u16_at(5) as usize, header[7]);
    let color_bytes = color_bits.div_ceil(8) as usize;
    let table_length = if has_palette == 1 { count * color_bytes } else { 0 };
    let table = rest[id_length..].get(..table_length).ok_or(DecodeError::Truncated)?;
    let mut palette = Vec::new();
    if kind == Kind::Palette {
        if table.is_empty() {
            return Err(DecodeError::Invalid("no palette"));
        }
        if !matches!(color_bits, 15 | 16 | 24 | 32) {
            return Err(DecodeError::Invalid("bits per color"));
        }
        palette.resize(first, [0, 0, 0, 255]);
        palette.extend(table.chunks_exact(color_bytes).map(unpack));
    }

    let alpha = match kind {
        Kind::Gray => alpha(file, bits_per_pixel, descriptor, bits_per_pixel == 16),
        Kind::Color => alpha(file, bits_per_pixel, descriptor, bits_per_pixel == 32),
        Kind::Palette => alpha(file, color_bits, descriptor, color_bits == 32),
    };
    if alpha == Alpha::None {
        palette.iter_mut().for_each(|color| color[3] = 255);
    }
    Ok(Header {
        info: Info { width, height, kind, bits_per_pixel, run_lengths, alpha, id: id.to_vec() },
        palette,
        pixels: &rest[id_length + table_length..],
        right_to_left: descriptor & 0x10 != 0,
        top_down: descriptor & 0x20 != 0,
        passes: match descriptor >> 6 {
            0 => 1,
            1 => 2,
            2 => 4,
            _ => return Err(DecodeError::Invalid("order of the rows")),
        },
    })
}

/// Finds out whether there is alpha in colors of so many bits. Files disagree on how
/// to say it. `is_usual` tells whether to expect it if the file says nothing.
fn alpha(file: &[u8], bits: u8, descriptor: u8, is_usual: bool) -> Alpha {
    // 24 bits have no place for it, nor do 8. For 15, there is one, but it is unused.
    if !matches!(bits, 16 | 32) {
        return Alpha::None;
    }
    let is_stated = descriptor & 15 != 0;
    match attributes(file) {
        Some(4) => Alpha::Premultiplied,
        Some(3) => Alpha::Straight,
        // The bits have no meaning.
        Some(1 | 2) => Alpha::None,
        // There is none, unless the header says something else.
        Some(0) if !is_stated => Alpha::None,
        // Many programs write 32 bits with alpha, but do not say that it is there.
        _ if is_stated || is_usual => Alpha::Straight,
        _ => Alpha::None,
    }
}

/// What version 2 of the format says about alpha, in a part near the end of the file.
fn attributes(file: &[u8]) -> Option<u8> {
    if !has_footer(file) {
        return None;
    }
    let start = file[file.len() - FOOTER..].first_chunk()?;
    let start = u32::from_le_bytes(*start) as usize;
    if start < HEADER {
        return None;
    }
    let extension = file.get(start..)?.get(..495)?;
    (u16::from_le_bytes([extension[0], extension[1]]) >= 495).then_some(extension[494])
}

fn index(pixel: &[u8]) -> usize {
    match *pixel {
        [low, high, ..] => u16::from_le_bytes([low, high]) as usize,
        [index] => index as usize,
        [] => 0,
    }
}

/// Turns a color of 2 to 4 bytes into RGBA.
fn unpack(color: &[u8]) -> [u8; 4] {
    match *color {
        [b, g, r, a] => [r, g, b, a],
        [b, g, r] => [r, g, b, 255],
        [low, high, ..] => {
            let value = u16::from_le_bytes([low, high]) as u32;
            // From 5 to 8 bits, rounded to nearest.
            let scale = |shift: u32| (((value >> shift & 31) * 255 + 15) / 31) as u8;
            [scale(10), scale(5), scale(0), if value >> 15 == 1 { 255 } else { 0 }]
        }
        _ => [0, 0, 0, 255],
    }
}

/// Returns up to `count` pixels of so many bytes each, fewer if the data ends early.
fn read_run_lengths(mut data: &[u8], bytes: usize, count: usize) -> Vec<u8> {
    let length = count * bytes;
    let mut out = Vec::with_capacity(length);
    while out.len() < length {
        let Some((&packet, rest)) = data.split_first() else { break };
        let packet_length = ((packet & 127) as usize + 1) * bytes;
        // Packets can go on in the next row, although the format advises against it.
        let wanted = packet_length.min(length - out.len());
        if packet >= 128 {
            let Some(pixel) = rest.get(..bytes) else { break };
            for _ in 0..wanted / bytes {
                out.extend_from_slice(pixel);
            }
            data = &rest[bytes..];
        } else {
            let list = &rest[..wanted.min(rest.len())];
            out.extend_from_slice(list);
            if list.len() < wanted {
                break;
            }
            data = rest.get(packet_length..).unwrap_or_default();
        }
    }
    out
}
