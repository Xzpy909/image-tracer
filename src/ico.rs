//! ICO and CUR, the icons and cursors of Windows.
//!
//! These files hold one picture in several sizes. Small ones are usually bitmaps
//! like in BMP files, and large ones PNG files. This crate does not decode PNG, but
//! [`Entry::png`] gives the PNG file for another decoder:
//!
//! ```no_run
//! use image_tracer::ico::IcoFile;
//!
//! let file = std::fs::read("icon.ico")?;
//! let icon = IcoFile::new(&file)?;
//! let entry = icon.largest();
//! if let Some(png) = entry.png() {
//!     // Give it to a PNG decoder.
//! } else {
//!     let rgba = icon.decode(entry)?.to_rgba8();
//! }
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

use crate::bmp::{self, Compression, Info, Masks};
use crate::{Channels, DecodeError, Image, Samples, Settings};

const DIRECTORY: usize = 6;
const DIRECTORY_ENTRY: usize = 16;
const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";

/// Whether this is certainly an icon or a cursor. TGA files can start the same way,
/// but do not go on with a list of images.
pub(crate) fn is_ico(file: &[u8]) -> bool {
    let Some(count) = count(file).filter(|&count| count > 0) else {
        return false;
    };
    let start = file.get(DIRECTORY + 12..).and_then(|f| f.first_chunk());
    start.is_some_and(|start| {
        let start = u32::from_le_bytes(*start) as usize;
        start >= DIRECTORY + count * DIRECTORY_ENTRY && start < file.len()
    })
}

/// The number of images, if this looks like the start of an icon or a cursor.
fn count(file: &[u8]) -> Option<usize> {
    match file {
        [0, 0, 1 | 2, 0, low, high, ..] => Some(u16::from_le_bytes([*low, *high]) as usize),
        _ => None,
    }
}

/// An icon or a cursor held in memory.
#[derive(Clone, Debug)]
pub struct IcoFile<'a> {
    entries: Vec<Entry<'a>>,
    is_cursor: bool,
    settings: Settings,
}

/// One of the images in a file.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Entry<'a> {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Bits per pixel, or 0 if the image is damaged and nothing else tells.
    pub bits_per_pixel: u16,
    /// The pixel that a cursor points with, counted from the top left. Icons have
    /// none.
    pub hotspot: Option<(u16, u16)>,
    /// From the start of the image to the end of the file.
    data: &'a [u8],
    /// How long the image is said to be.
    length: usize,
    /// The height in the list of images.
    listed_height: u32,
    /// Whether the start of the image makes sense.
    is_readable: bool,
}

impl<'a> Entry<'a> {
    /// The PNG file, if the image is one.
    pub fn png(&self) -> Option<&'a [u8]> {
        self.data.starts_with(PNG).then(|| self.data.get(..self.length).unwrap_or(self.data))
    }
}

impl<'a> IcoFile<'a> {
    /// Reads the list of images.
    pub fn new(file: &'a [u8]) -> Result<Self, DecodeError> {
        let count = count(file).ok_or(DecodeError::UnknownFormat)?;
        if count == 0 {
            return Err(DecodeError::Invalid("no images"));
        }
        let is_cursor = file[2] == 2;
        let list = file[DIRECTORY..].get(..count * DIRECTORY_ENTRY);
        let list = list.ok_or(DecodeError::Truncated)?.as_chunks::<DIRECTORY_ENTRY>().0;
        let entries = list.iter().map(|entry| read_entry(file, entry, is_cursor)).collect();
        Ok(IcoFile { entries, is_cursor, settings: Settings::default() })
    }

    /// Sets the most bytes the pixels of an image may take up, as a guard
    /// against files that claim to be huge. The default is 1 GiB.
    pub fn max_bytes(mut self, max_bytes: usize) -> Self {
        self.settings.max_bytes = max_bytes;
        self
    }

    /// Whether to get what can be got from damaged images. Pixels that cannot be
    /// read are transparent.
    pub fn tolerant(mut self, tolerant: bool) -> Self {
        self.settings.tolerant = tolerant;
        self
    }

    /// Whether this is a cursor and not an icon.
    pub fn is_cursor(&self) -> bool {
        self.is_cursor
    }

    /// All images, in the order of the file. There is at least one.
    pub fn entries(&self) -> &[Entry<'a>] {
        &self.entries
    }

    /// The largest image. If there are several of that size, it is the first one of
    /// those with the most bits per pixel.
    pub fn largest(&self) -> &Entry<'a> {
        let rank = |e: &Entry| (e.is_readable, e.width as u64 * e.height as u64, e.bits_per_pixel);
        // Of equal ones, `max_by_key` gives the last.
        self.entries.iter().rev().max_by_key(|e| rank(e)).expect("`new` checks that there is one")
    }

    /// Decodes an image to RGBA. PNG files give [`DecodeError::Unsupported`]; get
    /// them with [`Entry::png`].
    ///
    /// Cursors can have pixels that invert what is below them. Those become
    /// transparent.
    pub fn decode(&self, entry: &Entry) -> Result<Image, DecodeError> {
        if entry.png().is_some() {
            return Err(DecodeError::Unsupported("PNG in an icon, which `Entry::png` gives"));
        }
        let (info, start) = read_header(entry.data, entry.listed_height)?;
        let (width, height) = (info.width, info.height);
        let size = self.settings.samples(width, height, 4, 1)?;
        let input = entry.data.get(start..).unwrap_or_default();
        let mut pixels = bmp::pixels::read::<4>(&info, input, &self.settings)?;
        debug_assert_eq!(pixels.data.len(), size);

        // One bit for each pixel follows, which is set where the image is
        // transparent. Images with alpha have it too, but it does not count.
        if !pixels.has_alpha {
            let stride = |bits: u64| (width as u64 * bits).div_ceil(32) * 4;
            let start = stride(info.bits_per_pixel as u64) as u128 * height as u128;
            let mask = usize::try_from(start).ok().and_then(|start| input.get(start..));
            let mask = mask.unwrap_or_default();
            let stride = stride(1) as usize;
            // The padding of the last row may be missing.
            let needed = stride * (height as usize - 1) + (width as usize).div_ceil(8);
            // With 32 bits, some programs leave it out.
            if mask.len() < needed && !(mask.is_empty() && info.bits_per_pixel == 32) {
                if !self.settings.tolerant {
                    return Err(DecodeError::Truncated);
                }
                pixels.damaged = true;
            }
            let out = pixels.data.as_chunks_mut::<4>().0;
            for (y, row) in mask.chunks(stride).take(height as usize).enumerate() {
                let y = if info.top_down { y } else { height as usize - 1 - y };
                let bits = row.iter().flat_map(|byte| (0..8).map(move |i| byte << i & 0x80 != 0));
                let to = &mut out[y * width as usize..][..width as usize];
                for (pixel, _) in to.iter_mut().zip(bits).filter(|(_, is_clear)| *is_clear) {
                    *pixel = [0; 4];
                }
            }
        }
        let image = Image::new(width, height, Channels::Rgba, Samples::U8(pixels.data));
        Ok(Image { damaged: pixels.damaged, ..image })
    }
}

fn read_entry<'a>(file: &'a [u8], entry: &[u8; DIRECTORY_ENTRY], is_cursor: bool) -> Entry<'a> {
    let u16_at = |at: usize| u16::from_le_bytes([entry[at], entry[at + 1]]);
    let u32_at = |at: usize| u16_at(at) as usize | (u16_at(at + 2) as usize) << 16;
    let size = |size: u8| if size == 0 { 256 } else { size as u32 };
    let data = file.get(u32_at(12)..).unwrap_or_default();
    let mut entry = Entry {
        width: size(entry[0]),
        height: size(entry[1]),
        bits_per_pixel: if is_cursor { 0 } else { u16_at(6) },
        hotspot: is_cursor.then(|| (u16_at(4), u16_at(6))),
        data,
        length: u32_at(8),
        listed_height: size(entry[1]),
        is_readable: false,
    };
    // The list is often wrong or not exact, so the image itself counts.
    let found = if data.starts_with(PNG) {
        png_size(data)
    } else {
        read_header(data, entry.height)
            .ok()
            .map(|(i, _)| (i.width, i.height, i.bits_per_pixel as u16))
    };
    if let Some((width, height, bits_per_pixel)) = found {
        entry = Entry { width, height, bits_per_pixel, is_readable: true, ..entry };
    }
    entry
}

/// Width, height and bits per pixel of a PNG file.
fn png_size(png: &[u8]) -> Option<(u32, u32, u16)> {
    let header: &[u8; 14] = png.get(12..)?.first_chunk()?;
    let [b'I', b'H', b'D', b'R', size @ .., depth, color] = header else {
        return None;
    };
    let size: &[[u8; 4]] = size.as_chunks().0;
    let samples = match color {
        2 => 3,
        4 => 2,
        6 => 4,
        _ => 1,
    };
    let (width, height) = (u32::from_be_bytes(size[0]), u32::from_be_bytes(size[1]));
    (width > 0 && height > 0).then_some((width, height, *depth as u16 * samples))
}

/// Reads the header of a bitmap, and tells where its pixels start.
fn read_header(data: &[u8], listed_height: u32) -> Result<(Info, usize), DecodeError> {
    let bmp::header::Header { mut info, pixels } = bmp::header::read_dib(data, 0, 0)?;
    if info.compression != Compression::None {
        return Err(DecodeError::Unsupported("run lengths in an icon"));
    }
    // The height includes the mask. Some programs leave the mask out with 32 bits, and
    // give the height of the image alone.
    if info.bits_per_pixel != 32 || info.height != listed_height {
        info.height /= 2;
    }
    if info.height == 0 {
        return Err(DecodeError::Invalid("image dimensions"));
    }
    // Unlike in BMP files, the fourth byte is alpha without saying so.
    if let (32, Some(Masks { alpha: alpha @ 0, red: 0xFF_0000, green: 0xFF00, blue: 0xFF })) =
        (info.bits_per_pixel, &mut info.masks)
    {
        *alpha = 0xFF00_0000;
    }
    Ok((info, pixels))
}
