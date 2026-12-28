//! PBM, PGM, PPM, PAM and PFM, the simple formats of Netpbm.
//!
//! ```
//! use image_tracer::pnm;
//!
//! let image = pnm::Decoder::new(b"P2 3 1 9 0 9 3").decode()?;
//! assert_eq!(image.to_rgb8(), [0, 0, 0, 255, 255, 255, 85, 85, 85]);
//! # Ok::<(), image_tracer::DecodeError>(())
//! ```
//!
//! Files can hold several images after each other. The first one is decoded.

use crate::{Channels, DecodeError, Image, Samples, Settings};

pub(crate) fn is_pnm(file: &[u8]) -> bool {
    matches!(file, [b'P', b'1'..=b'7' | b'f' | b'F', next, ..]
        if next.is_ascii_whitespace() || *next == b'#')
}

/// Everything about an image except its pixels.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct Info {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Which of the formats it is.
    pub kind: Kind,
    /// What the samples of a pixel are.
    pub channels: Channels,
    /// How samples are stored.
    pub range: Range,
}

/// The formats of Netpbm.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[allow(missing_docs)]
pub enum Kind {
    /// Black and white, as digits.
    PlainPbm,
    /// Gray, as decimal numbers.
    PlainPgm,
    /// Colors, as decimal numbers.
    PlainPpm,
    /// Black and white, one bit per pixel.
    Pbm,
    /// Gray.
    Pgm,
    /// Colors.
    Ppm,
    /// Any of these, also with alpha.
    Pam,
    /// Gray or colors, with floating point samples.
    Pfm,
}

/// How samples are stored.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub enum Range {
    /// From 0 to this number, which is at most 65535. The decoder scales samples to
    /// the whole range of 8 or 16 bits.
    To(u16),
    /// Floating point numbers.
    Float {
        /// A number that programs can use to tell what a sample of 1 means. The
        /// decoder does not apply it.
        scale: f32,
        /// The order of the bytes.
        little_endian: bool,
    },
}

/// Decodes an image of Netpbm held in memory.
///
/// Images with up to 8 bits per sample get [`Samples::U8`], those with more
/// [`Samples::U16`], and PFM [`Samples::F32`].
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

    /// Sets the most bytes the pixels of an image may take up, as a guard
    /// against files that claim to be huge. The default is 1 GiB.
    pub fn max_bytes(mut self, max_bytes: usize) -> Self {
        self.settings.max_bytes = max_bytes;
        self
    }

    /// Whether to get what can be got from files that end too early. Samples that
    /// are missing are zero.
    pub fn tolerant(mut self, tolerant: bool) -> Self {
        self.settings.tolerant = tolerant;
        self
    }

    /// Reads everything but the pixels.
    pub fn read_info(&self) -> Result<Info, DecodeError> {
        Ok(read_header(self.file)?.0)
    }

    /// Decodes the image.
    pub fn decode(&self) -> Result<Image, DecodeError> {
        let (info, data) = read_header(self.file)?;
        let (width, height) = (info.width as usize, info.height as usize);
        let bytes = match info.range {
            Range::To(..=255) => 1,
            Range::To(_) => 2,
            Range::Float { .. } => 4,
        };
        let count = self.settings.samples(info.width, info.height, info.channels.count(), bytes)?;
        // Files that are far too short should not take up memory.
        let shortest = match info.kind {
            Kind::PlainPbm => count,
            Kind::PlainPgm | Kind::PlainPpm => count.saturating_mul(2) - 1,
            Kind::Pbm => width.div_ceil(8) * height,
            _ => count * bytes,
        };
        if data.len() < shortest && !self.settings.tolerant {
            return Err(DecodeError::Truncated);
        }

        let mut error = None;
        let samples = match (info.kind, info.range) {
            (Kind::PlainPbm, _) => {
                let mut out = Vec::with_capacity(count);
                let mut data = data;
                while out.len() < count {
                    data = skip_space(data);
                    let Some((digit, rest)) = data.split_first() else { break };
                    data = rest;
                    out.push(match digit {
                        b'0' => 255,
                        b'1' => 0,
                        _ => {
                            error = Some(DecodeError::Invalid("digit"));
                            break;
                        }
                    });
                }
                Samples::U8(out)
            }
            (Kind::PlainPgm | Kind::PlainPpm, Range::To(max)) => {
                let mut numbers = Vec::with_capacity(count);
                let mut data = data;
                while numbers.len() < count {
                    data = skip_space(data);
                    if data.is_empty() {
                        break;
                    }
                    let Some((number, rest)) = number(data) else {
                        error = Some(DecodeError::Invalid("number"));
                        break;
                    };
                    data = rest;
                    numbers.push(number.min(max as u32) as u16);
                }
                scale(numbers.into_iter(), max, count)
            }
            (Kind::Pbm, _) => {
                let mut out = Vec::with_capacity(count);
                for row in data.chunks(width.div_ceil(8)).take(height) {
                    let bits = row.iter().flat_map(|byte| (0..8).map(move |i| byte << i & 0x80));
                    out.extend(bits.take(width).map(|bit| if bit == 0 { 255 } else { 0 }));
                }
                Samples::U8(out)
            }
            (_, Range::To(max @ ..=255)) => {
                scale(data.iter().take(count).map(|&sample| sample as u16), max, count)
            }
            (_, Range::To(max)) => {
                let samples = data.as_chunks().0.iter().take(count);
                scale(samples.map(|sample| u16::from_be_bytes(*sample)), max, count)
            }
            (_, Range::Float { little_endian, .. }) => {
                // Rows start at the bottom.
                let row_length = width * info.channels.count();
                let mut out = vec![0.0; count];
                let rows = out.chunks_exact_mut(row_length).rev();
                let mut found = 0;
                for (to, row) in rows.zip(data.chunks(row_length * 4)) {
                    for (to, sample) in to.iter_mut().zip(row.as_chunks().0) {
                        *to = if little_endian {
                            f32::from_le_bytes(*sample)
                        } else {
                            f32::from_be_bytes(*sample)
                        };
                        found += 1;
                    }
                }
                if found < count {
                    error = Some(DecodeError::Truncated);
                }
                Samples::F32(out)
            }
        };
        let (samples, is_complete) = fill(samples, count);
        if !is_complete {
            error.get_or_insert(DecodeError::Truncated);
        }
        let damaged = error.is_some();
        if let Some(error) = error.filter(|_| !self.settings.tolerant) {
            return Err(error);
        }
        let image = Image::new(info.width, info.height, info.channels, samples);
        Ok(Image { damaged, ..image })
    }
}

/// Adds zeros if there are too few samples, and tells whether there were enough.
fn fill(mut samples: Samples, count: usize) -> (Samples, bool) {
    let found = match &mut samples {
        Samples::U8(samples) => {
            let found = samples.len();
            samples.resize(count, 0);
            found
        }
        Samples::U16(samples) => {
            let found = samples.len();
            samples.resize(count, 0);
            found
        }
        Samples::F32(samples) => samples.len(),
    };
    (samples, found == count)
}

/// Scales from `0..=max` to the range of 8 or 16 bits, rounding to nearest.
fn scale(samples: impl Iterator<Item = u16>, max: u16, capacity: usize) -> Samples {
    let limit = max as u32;
    if max <= 255 {
        let table: [u8; 256] =
            std::array::from_fn(|i| (((i as u32).min(limit) * 255 + limit / 2) / limit) as u8);
        let mut out = Vec::with_capacity(capacity);
        out.extend(samples.map(|sample| table[sample.min(255) as usize]));
        Samples::U8(out)
    } else {
        let mut out = Vec::with_capacity(capacity);
        out.extend(samples.map(|sample| {
            let sample = (sample as u32).min(limit) as u64;
            ((sample * 65535 + limit as u64 / 2) / limit as u64) as u16
        }));
        Samples::U16(out)
    }
}

/// Reads the header, and also returns what follows it.
fn read_header(file: &[u8]) -> Result<(Info, &[u8]), DecodeError> {
    if !is_pnm(file) {
        return Err(DecodeError::UnknownFormat);
    }
    let mut rest = &file[2..];
    let (kind, channels) = match file[1] {
        b'1' => (Kind::PlainPbm, Channels::Gray),
        b'2' => (Kind::PlainPgm, Channels::Gray),
        b'3' => (Kind::PlainPpm, Channels::Rgb),
        b'4' => (Kind::Pbm, Channels::Gray),
        b'5' => (Kind::Pgm, Channels::Gray),
        b'6' => (Kind::Ppm, Channels::Rgb),
        b'7' => return read_pam(rest),
        b'f' => (Kind::Pfm, Channels::Gray),
        _ => (Kind::Pfm, Channels::Rgb),
    };
    let width = header_number(&mut rest)?;
    let height = header_number(&mut rest)?;
    let range = match kind {
        Kind::PlainPbm | Kind::Pbm => Range::To(1),
        Kind::Pfm => {
            let scale: f32 = header_word(&mut rest)?.parse().unwrap_or(0.0);
            if scale == 0.0 || !scale.is_finite() {
                return Err(DecodeError::Invalid("scale"));
            }
            Range::Float { scale: scale.abs(), little_endian: scale < 0.0 }
        }
        _ => largest_sample(header_number(&mut rest)?)?,
    };
    // A single space or line break separates the header from the pixels.
    let data = rest.get(1..).unwrap_or_default();
    Ok((check_size(Info { width, height, kind, channels, range })?, data))
}

/// PAM has a line for each part of the header.
fn read_pam(mut rest: &[u8]) -> Result<(Info, &[u8]), DecodeError> {
    let (mut width, mut height, mut depth, mut max) = (0, 0, 0, 0);
    let mut kind = Vec::new();
    loop {
        let end = rest.iter().position(|&byte| byte == b'\n').ok_or(DecodeError::Truncated)?;
        let line = rest[..end].trim_ascii();
        rest = &rest[end + 1..];
        if line.is_empty() || line[0] == b'#' {
            continue;
        }
        let split = line.iter().position(u8::is_ascii_whitespace).unwrap_or(line.len());
        let (name, value) = (&line[..split], line[split..].trim_ascii());
        let field = match name {
            b"ENDHDR" => break,
            b"WIDTH" => &mut width,
            b"HEIGHT" => &mut height,
            b"DEPTH" => &mut depth,
            b"MAXVAL" => &mut max,
            b"TUPLTYPE" => {
                // Several of these lines make up one name.
                if !kind.is_empty() {
                    kind.push(b' ');
                }
                kind.extend_from_slice(value);
                continue;
            }
            _ => return Err(DecodeError::Invalid("header")),
        };
        *field = number(value)
            .filter(|(_, rest)| rest.is_empty())
            .ok_or(DecodeError::Invalid("header"))?
            .0;
    }
    let channels = match (depth, kind.as_slice()) {
        (1, b"" | b"BLACKANDWHITE" | b"GRAYSCALE") => Channels::Gray,
        (2, b"" | b"BLACKANDWHITE_ALPHA" | b"GRAYSCALE_ALPHA") => Channels::GrayAlpha,
        (3, b"" | b"RGB") => Channels::Rgb,
        (4, b"" | b"RGB_ALPHA") => Channels::Rgba,
        (0, _) => return Err(DecodeError::Invalid("number of channels")),
        _ => return Err(DecodeError::Unsupported("PAM with other channels")),
    };
    let range = largest_sample(max)?;
    Ok((check_size(Info { width, height, kind: Kind::Pam, channels, range })?, rest))
}

fn check_size(info: Info) -> Result<Info, DecodeError> {
    if info.width == 0 || info.height == 0 {
        return Err(DecodeError::Invalid("image dimensions"));
    }
    Ok(info)
}

fn largest_sample(max: u32) -> Result<Range, DecodeError> {
    match u16::try_from(max) {
        Ok(max @ 1..) => Ok(Range::To(max)),
        _ => Err(DecodeError::Invalid("largest sample")),
    }
}

/// Leaves out white space and comments, which go on until the end of the line.
fn skip_space(mut data: &[u8]) -> &[u8] {
    loop {
        data = data.trim_ascii_start();
        if data.first() != Some(&b'#') {
            return data;
        }
        let end = data.iter().position(|byte| matches!(byte, b'\n' | b'\r'));
        data = &data[end.unwrap_or(data.len())..];
    }
}

/// Reads a decimal number. Those that are too large become the largest there is.
fn number(data: &[u8]) -> Option<(u32, &[u8])> {
    let length = data.iter().take_while(|byte| byte.is_ascii_digit()).count();
    let (digits, rest) = data.split_at(length);
    let number = digits.iter().fold(0u32, |number, digit| {
        number.saturating_mul(10).saturating_add((digit - b'0') as u32)
    });
    (length > 0).then_some((number, rest))
}

fn header_number(rest: &mut &[u8]) -> Result<u32, DecodeError> {
    let data = skip_space(rest);
    if data.is_empty() {
        return Err(DecodeError::Truncated);
    }
    let (number, after) = number(data).ok_or(DecodeError::Invalid("header"))?;
    *rest = after;
    Ok(number)
}

fn header_word<'a>(rest: &mut &'a [u8]) -> Result<&'a str, DecodeError> {
    let data = skip_space(rest);
    let length = data.iter().take_while(|byte| !byte.is_ascii_whitespace()).count();
    if length == data.len() {
        return Err(DecodeError::Truncated);
    }
    let (word, after) = data.split_at(length);
    *rest = after;
    std::str::from_utf8(word).map_err(|_| DecodeError::Invalid("header"))
}
