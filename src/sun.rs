//! Sun Raster, the images of old Sun workstations.

use crate::{Channels, DecodeError, Image, Samples};

const HEADER: usize = 32;

pub(crate) fn is_sun(file: &[u8]) -> bool {
    file.starts_with(&[0x59, 0xA6, 0x6A, 0x95])
}

/// Everything about an image except its pixels.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Info {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Bits per pixel: 1, 4, 8, 24 or 32. Of 32, only 24 are used.
    pub bits_per_pixel: u8,
    /// Whether the pixels are compressed with run lengths.
    pub run_lengths: bool,
    /// The colors that the pixels are indices of. It is empty if they are colors or gray
    /// themselves.
    pub palette: Vec<[u8; 3]>,
}

decoder! {
    /// Decodes a Sun Raster file held in memory.
}

struct Header<'a> {
    info: Info,
    /// Whether red comes first, and not blue.
    is_rgb: bool,
    pixels: &'a [u8],
}

impl Decoder<'_> {
    /// Reads everything but the pixels.
    pub fn read_info(&self) -> Result<Info, DecodeError> {
        Ok(self.read_header()?.info)
    }

    fn read_header(&self) -> Result<Header<'_>, DecodeError> {
        if !is_sun(self.file) {
            return Err(DecodeError::UnknownFormat);
        }
        let (header, rest) =
            self.file.split_first_chunk::<HEADER>().ok_or(DecodeError::Truncated)?;
        let numbers = header.as_chunks().0;
        let [_, width, height, bits, _, kind, map_kind, map_length] =
            std::array::from_fn(|i| u32::from_be_bytes(numbers[i]));
        if width == 0 || height == 0 {
            return Err(DecodeError::Invalid("image dimensions"));
        }
        if !matches!(bits, 1 | 4 | 8 | 24 | 32) {
            return Err(DecodeError::Invalid("bits per pixel"));
        }
        if kind > 3 {
            return Err(DecodeError::Unsupported("this kind of Sun Raster"));
        }
        let (map, pixels) =
            rest.split_at_checked(map_length as usize).ok_or(DecodeError::Truncated)?;
        let mut palette = Vec::new();
        if map_kind == 1 && bits <= 8 {
            // All reds, then all greens, then all blues.
            let count = map.len() / 3;
            palette.extend((0..count).map(|i| [map[i], map[count + i], map[2 * count + i]]));
        }
        Ok(Header {
            info: Info {
                width,
                height,
                bits_per_pixel: bits as u8,
                run_lengths: kind == 2,
                palette,
            },
            is_rgb: kind == 3,
            pixels,
        })
    }

    /// Decodes the image.
    pub fn decode(&self) -> Result<Image, DecodeError> {
        let Header { info, is_rgb, pixels } = self.read_header()?;
        let has_colors = info.bits_per_pixel > 8 || !info.palette.is_empty();
        let channels = if has_colors { Channels::Rgb } else { Channels::Gray };
        let count = self.settings.samples(info.width, info.height, channels.count(), 1)?;
        let width = info.width as usize;
        let row_length = (width as u64 * info.bits_per_pixel as u64).div_ceil(16) as usize * 2;
        let length = row_length * info.height as usize;

        // Three bytes stand for up to 256.
        let is_short = info.run_lengths && pixels.len() < length / 256;
        self.settings.check(if is_short { Err(DecodeError::Truncated) } else { Ok(()) })?;
        let unpacked;
        let stored = if info.run_lengths {
            unpacked = read_run_lengths(pixels, length);
            &unpacked[..]
        } else {
            &pixels[..length.min(pixels.len())]
        };
        // Some files leave out the padding of the last row.
        let used = (width as u64 * info.bits_per_pixel as u64).div_ceil(8) as usize;
        let is_complete = stored.len() >= length - (row_length - used);
        let result = if is_complete { Ok(()) } else { Err(DecodeError::Truncated) };
        let damaged = self.settings.check(result)?;

        let mut samples = vec![0; count];
        let rows = samples.chunks_exact_mut(width * channels.count());
        let color = |index: u8| info.palette.get(index as usize).copied().unwrap_or_default();
        for (to, row) in rows.zip(stored.chunks(row_length)) {
            let bits = info.bits_per_pixel;
            match bits {
                24 | 32 => {
                    let bytes = bits as usize / 8;
                    for (to, from) in to.as_chunks_mut().0.iter_mut().zip(row.chunks_exact(bytes)) {
                        // The unused byte comes first.
                        let &[a, b, c] = from.last_chunk().expect("pixels have 3 or 4 bytes");
                        *to = if is_rgb { [a, b, c] } else { [c, b, a] };
                    }
                }
                _ => {
                    let per_byte = 8 / bits;
                    let max = (1u16 << bits) as u8;
                    let max = max.wrapping_sub(1);
                    let indices = row.iter().flat_map(|&byte| {
                        (0..per_byte).map(move |i| byte >> (8 - bits * (i + 1)) & max)
                    });
                    if has_colors {
                        let to = to.as_chunks_mut().0.iter_mut();
                        to.zip(indices).for_each(|(to, index)| *to = color(index));
                    } else {
                        // With one bit, zero is white.
                        let gray =
                            |value| if bits == 1 { 255 - value * 255 } else { value * (255 / max) };
                        to.iter_mut().zip(indices).for_each(|(to, value)| *to = gray(value));
                    }
                }
            }
        }
        let image = Image::new(info.width, info.height, channels, Samples::U8(samples));
        Ok(Image { damaged, ..image })
    }
}

/// Returns up to `length` bytes, fewer if the data ends early.
fn read_run_lengths(data: &[u8], length: usize) -> Vec<u8> {
    let mut data = data.iter().copied();
    let mut out = Vec::with_capacity(length);
    while out.len() < length {
        let Some(byte) = data.next() else { break };
        if byte != 0x80 {
            out.push(byte);
            continue;
        }
        // A run, or the byte itself.
        match data.next() {
            None => break,
            Some(0) => out.push(byte),
            Some(count) => {
                let Some(value) = data.next() else { break };
                let end = (out.len() + count as usize + 1).min(length);
                out.resize(end, value);
            }
        }
    }
    out
}
