//! The HDR format of Radiance (RGBE), for light that is much brighter than white.
//!
//! The samples are linear light, as floating point numbers.

use crate::{Channels, DecodeError, Image, Samples};

pub(crate) fn is_hdr(file: &[u8]) -> bool {
    file.starts_with(b"#?RADIANCE") || file.starts_with(b"#?RGBE")
}

/// Everything about an image except its pixels.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct Info {
    /// Width in pixels, after the image was turned as the file says.
    pub width: u32,
    /// Height in pixels, after the image was turned as the file says.
    pub height: u32,
    /// What the light was multiplied with before it was stored. The decoder does not revert
    /// it. It is 1 if the file does not say it.
    pub exposure: f32,
}

decoder! {
    /// Decodes a Radiance HDR file held in memory.
}

struct Header<'a> {
    info: Info,
    /// Lines of pixels are columns of the image, and not rows.
    is_turned: bool,
    /// The first line, and the first pixel of a line, is at the right or at the bottom.
    is_reversed: (bool, bool),
    pixels: &'a [u8],
}

impl Decoder<'_> {
    /// Reads everything but the pixels.
    pub fn read_info(&self) -> Result<Info, DecodeError> {
        Ok(self.read_header()?.info)
    }

    fn read_header(&self) -> Result<Header<'_>, DecodeError> {
        if !is_hdr(self.file) {
            return Err(DecodeError::UnknownFormat);
        }
        let mut rest = self.file;
        let mut line = || {
            let end = rest.iter().position(|&byte| byte == b'\n').ok_or(DecodeError::Truncated)?;
            let line = rest[..end].trim_ascii();
            rest = &rest[end + 1..];
            Ok(line)
        };
        let mut exposure = 1.0;
        loop {
            let line = line()?;
            if line.is_empty() {
                break;
            }
            if let Some(format) = line.strip_prefix(b"FORMAT=") {
                match format.trim_ascii() {
                    b"32-bit_rle_rgbe" => {}
                    b"32-bit_rle_xyze" => return Err(DecodeError::Unsupported("XYZ colors")),
                    _ => return Err(DecodeError::Invalid("format of the pixels")),
                }
            } else if let Some(value) = line.strip_prefix(b"EXPOSURE=") {
                // Each program that changed the exposure adds another line.
                let value = std::str::from_utf8(value).ok().and_then(|v| v.trim().parse().ok());
                exposure *= value.filter(|&v: &f32| v.is_finite() && v > 0.0).unwrap_or(1.0);
            }
        }

        // Such as "-Y 480 +X 640", which starts at the top left.
        let error = DecodeError::Invalid("image dimensions");
        let line = std::str::from_utf8(line()?).map_err(|_| error.clone())?;
        let mut words = line.split_ascii_whitespace();
        let mut axis = || {
            let name = words.next()?;
            let length = words.next()?.parse().ok().filter(|&length: &u32| length > 0)?;
            Some((name, length))
        };
        let (Some((first, lines)), Some((second, length))) = (axis(), axis()) else {
            return Err(error);
        };
        let is_turned = match (first, second) {
            ("-Y" | "+Y", "-X" | "+X") => false,
            ("-X" | "+X", "-Y" | "+Y") => true,
            _ => return Err(error),
        };
        let is_reversed = |name| matches!(name, "+Y" | "-X");
        let (width, height) = if is_turned { (lines, length) } else { (length, lines) };
        Ok(Header {
            info: Info { width, height, exposure },
            is_turned,
            is_reversed: (is_reversed(first), is_reversed(second)),
            pixels: rest,
        })
    }

    /// Decodes the image.
    pub fn decode(&self) -> Result<Image, DecodeError> {
        let header = self.read_header()?;
        let Info { width, height, .. } = header.info;
        let count = self.settings.samples(width, height, 3, 4)?;
        let (length, lines) = if header.is_turned { (height, width) } else { (width, height) };
        // Every line has at least 4 bytes.
        let is_short = header.pixels.len() / 4 < lines as usize;
        self.settings.check(if is_short { Err(DecodeError::Truncated) } else { Ok(()) })?;

        let mut samples = vec![0.0; count];
        let pixels = samples.as_chunks_mut::<3>().0;
        // The line before is needed for old files.
        let mut line = vec![[0; 4]; length as usize];
        let mut data = header.pixels;
        let mut result = Ok(());
        for i in 0..lines as usize {
            let (found, error) = match read_line(&mut data, &mut line) {
                Ok(()) => (line.len(), None),
                Err((found, error)) => (found, Some(error)),
            };
            for (j, &pixel) in line[..found].iter().enumerate() {
                let (reversed_lines, reversed_pixels) = header.is_reversed;
                let i = if reversed_lines { lines as usize - 1 - i } else { i };
                let j = if reversed_pixels { length as usize - 1 - j } else { j };
                let (x, y) = if header.is_turned { (i, j) } else { (j, i) };
                pixels[y * width as usize + x] = light(pixel);
            }
            if let Some(error) = error {
                result = Err(error);
                break;
            }
        }
        let damaged = self.settings.check(result)?;
        let image = Image::new(width, height, Channels::Rgb, Samples::F32(samples));
        Ok(Image { damaged, ..image })
    }
}

/// The exponent in the last byte is for all three colors.
fn light([r, g, b, exponent]: [u8; 4]) -> [f32; 3] {
    if exponent == 0 {
        return [0.0; 3];
    }
    let scale = (exponent as f32 - 136.0).exp2();
    [r, g, b].map(|sample| sample as f32 * scale)
}

/// Reads a line. An error comes with the number of pixels before it.
fn read_line(data: &mut &[u8], line: &mut [[u8; 4]]) -> Result<(), (usize, DecodeError)> {
    match **data {
        [2, 2, high @ ..=127, low, ..]
            if (8..=0x7FFF).contains(&line.len())
                && u16::from_be_bytes([high, low]) as usize == line.len() =>
        {
            *data = &data[4..];
            // The four parts of the pixels are apart. A pixel needs all of them.
            for part in 0..4 {
                read_part(data, line, part).map_err(|error| (0, error))?;
            }
            Ok(())
        }
        _ => read_old_line(data, line),
    }
}

/// Reads the red, green, blue or exponent of all pixels in a line.
fn read_part(data: &mut &[u8], line: &mut [[u8; 4]], part: usize) -> Result<(), DecodeError> {
    let mut at = 0;
    while at < line.len() {
        let (&count, rest) = data.split_first().ok_or(DecodeError::Truncated)?;
        let is_run = count > 128;
        let count = if is_run { count - 128 } else { count } as usize;
        let to = line.get_mut(at..at + count).filter(|to| !to.is_empty());
        let to = to.ok_or(DecodeError::Invalid("length of a run"))?;
        let needed = if is_run { 1 } else { count };
        let (values, rest) = rest.split_at_checked(needed).ok_or(DecodeError::Truncated)?;
        to.iter_mut().zip(values.iter().cycle()).for_each(|(to, &value)| to[part] = value);
        at += count;
        *data = rest;
    }
    Ok(())
}

/// Reads whole pixels. A pixel of 1, 1, 1 repeats the one before it.
fn read_old_line(data: &mut &[u8], line: &mut [[u8; 4]]) -> Result<(), (usize, DecodeError)> {
    let mut at = 0;
    let mut shift = 0;
    while at < line.len() {
        let (&pixel, rest) = data.split_first_chunk().ok_or((at, DecodeError::Truncated))?;
        *data = rest;
        if let ([1, 1, 1, count], true) = (pixel, at > 0) {
            // Several in a row make up a larger number.
            let count = (count as usize).checked_shl(shift).unwrap_or(usize::MAX);
            let end = at.saturating_add(count).min(line.len());
            let last = line[at - 1];
            line[at..end].fill(last);
            at = end;
            shift = (shift + 8).min(24);
        } else {
            line[at] = pixel;
            at += 1;
            shift = 0;
        }
    }
    Ok(())
}
