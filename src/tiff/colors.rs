//! From the strips and tiles of a file to the samples of an image.

use super::directory::Bytes;
use super::layout::{Layout, YCbCr};
use super::samples::{integers, undo_differences, undo_float_differences, Sample, Stored};
use super::{compression, fax, flate, Alpha, Color, Compression, SampleFormat};
use crate::jpeg2000::Components;
use crate::{DecodeError, Samples, Settings};
use std::borrow::Cow;

/// Returns the samples, and whether some are missing.
pub(crate) fn decode(
    layout: &Layout,
    bytes: &Bytes,
    settings: &Settings,
) -> Result<(Samples, bool), DecodeError> {
    let info = &layout.info;
    match info.color {
        Color::Other(8..=10) => return Err(DecodeError::Unsupported("Lab colors")),
        Color::Other(5) => return Err(DecodeError::Unsupported("inks other than CMYK")),
        Color::Other(_) => return Err(DecodeError::Unsupported("this kind of color")),
        _ => {}
    }
    match info.compression {
        Compression::Jpeg | Compression::OldJpeg => {
            return Err(DecodeError::Unsupported("JPEG in TIFF"))
        }
        Compression::Other(_) => return Err(DecodeError::Unsupported("this compression")),
        _ => {}
    }
    let bits = info.bits_per_sample;
    let is_supported = match (info.color, info.sample_format) {
        (_, SampleFormat::Other(_)) => false,
        (Color::YCbCr, format) => bits == 8 && format == SampleFormat::Unsigned,
        (Color::Palette, format) => bits <= 16 && format == SampleFormat::Unsigned,
        (_, SampleFormat::Float) => matches!(bits, 16 | 24 | 32 | 64),
        _ => bits <= 32,
    };
    if !is_supported {
        return Err(DecodeError::Unsupported("this kind of samples"));
    }

    let reader = Reader { layout, bytes, settings };
    if info.color == Color::Palette {
        reader.palette()
    } else if info.sample_format == SampleFormat::Float {
        let (samples, damaged) = reader.colors::<f32>()?;
        Ok((Samples::F32(samples), damaged))
    } else if bits <= 8 {
        let (mut samples, damaged) = reader.colors::<u8>()?;
        if info.color == Color::YCbCr && info.compression != Compression::Jpeg2000 {
            layout.ycbcr.to_rgb(&mut samples, 3 + usize::from(info.alpha != Alpha::None));
        }
        Ok((Samples::U8(samples), damaged))
    } else {
        let (samples, damaged) = reader.colors::<u16>()?;
        Ok((Samples::U16(samples), damaged))
    }
}

struct Reader<'a> {
    layout: &'a Layout,
    bytes: &'a Bytes<'a>,
    settings: &'a Settings,
}

impl Reader<'_> {
    fn colors<T: Sample>(&self) -> Result<(Vec<T>, bool), DecodeError> {
        let layout = self.layout;
        // Missing pixels have to be zero after the colors were converted.
        let zero = T::default();
        let missing = match layout.info.color {
            Color::InvertedGray => vec![T::MAX],
            Color::Cmyk => vec![zero, zero, zero, T::MAX],
            // These are RGB already.
            Color::YCbCr if layout.info.compression == Compression::Jpeg2000 => vec![zero; 3],
            // Zero is far from gray here.
            Color::YCbCr => vec![zero, T::MIDDLE, T::MIDDLE],
            _ => vec![zero; layout.color_samples],
        };
        let (mut samples, damaged) = self.read(missing, size_of::<T>(), T::read)?;
        let has_alpha = layout.alpha_sample.is_some();
        let count = layout.color_samples + usize::from(has_alpha);
        if layout.info.alpha == Alpha::Premultiplied {
            for pixel in samples.chunks_exact_mut(count) {
                let (alpha, colors) = pixel.split_last_mut().expect("pixels have samples");
                colors.iter_mut().for_each(|color| *color = color.over(*alpha));
            }
        }
        match layout.info.color {
            Color::InvertedGray => {
                samples.iter_mut().step_by(count).for_each(|gray| *gray = gray.invert());
            }
            Color::Cmyk => {
                // One sample less for each pixel.
                let pixels = samples.len() / count;
                for i in 0..pixels {
                    let from = i * count;
                    let to = i * (count - 1);
                    let light = samples[from + 3].invert();
                    for sample in 0..3 {
                        samples[to + sample] = samples[from + sample].invert().times(light);
                    }
                    if has_alpha {
                        samples[to + 3] = samples[from + 4];
                    }
                }
                samples.truncate(pixels * (count - 1));
            }
            _ => {}
        }
        Ok((samples, damaged))
    }

    fn palette(&self) -> Result<(Samples, bool), DecodeError> {
        let layout = self.layout;
        let colors = layout.palette.len() / 3;
        if colors == 0 {
            return Err(DecodeError::Invalid("no palette"));
        }
        // Colors have 16 bits, but some programs write only 8.
        let shift = if layout.palette.iter().all(|&value| value < 256) { 0 } else { 8 };
        let palette: Vec<[u8; 3]> = (0..colors)
            .map(|i| [0, 1, 2].map(|sample| (layout.palette[sample * colors + i] >> shift) as u8))
            .collect();

        const MISSING: u16 = u16::MAX;
        let channels = 3 + usize::from(layout.alpha_sample.is_some());
        let (indices, damaged) = self.read(vec![MISSING], channels, |row, stored, out| {
            out.extend(integers(row, stored).map(|index| index as u16));
        })?;
        let mut out = Vec::with_capacity(indices.len() / (channels - 2) * channels);
        let largest = (1u32 << layout.info.bits_per_sample) - 1;
        for pixel in indices.chunks_exact(channels - 2) {
            let is_missing = damaged && pixel[0] == MISSING;
            let color = palette.get(pixel[0] as usize).filter(|_| !is_missing);
            out.extend(color.unwrap_or(&[0; 3]));
            if let Some(&alpha) = pixel.get(1) {
                out.push(((alpha as u32 * 255 + largest / 2) / largest) as u8);
            }
        }
        if layout.info.alpha == Alpha::Premultiplied {
            for [colors @ .., alpha] in out.as_chunks_mut::<4>().0 {
                colors.iter_mut().for_each(|color| *color = color.over(*alpha));
            }
        }
        Ok((Samples::U8(out), damaged))
    }

    /// Reads the samples for color and alpha of all pixels, and turns the image.
    ///
    /// `missing` is what the colors of missing pixels are, `bytes` the size of a pixel of
    /// the image per sample here, and `read_row` adds the samples of a row to a list.
    fn read<T: Copy + Default>(
        &self,
        missing: Vec<T>,
        bytes: usize,
        read_row: impl Fn(&[u8], Stored, &mut Vec<T>),
    ) -> Result<(Vec<T>, bool), DecodeError> {
        let layout = self.layout;
        let (width, height) = (layout.width as usize, layout.height as usize);
        let mut missing = missing;
        missing.extend(layout.alpha_sample.map(|_| T::default()));
        let count = missing.len();
        // Where in a stored pixel the samples are.
        let mut wanted: Vec<usize> = (0..layout.color_samples).collect();
        wanted.extend(layout.alpha_sample);
        let size = self.settings.samples(layout.width, layout.height, count, bytes)?;

        // Files that leave out where parts are do not have them.
        let part_count = layout.part_count();
        let found = part_count.min(layout.offsets.len() as u64);
        let mut damaged = found < part_count;
        if damaged && !self.settings.tolerant {
            return Err(DecodeError::Truncated);
        }

        let mut out = vec![T::default(); size];
        out.chunks_exact_mut(count).for_each(|pixel| pixel.copy_from_slice(&missing));
        let mut line = Vec::new();
        for i in 0..found {
            let part = layout.part(self.bytes, i);
            let (x, y) = (part.x as usize, part.y as usize);
            let place = match part.sample {
                Some(sample) => match wanted.iter().position(|&s| s == sample as usize) {
                    Some(place) => Some(place),
                    None => continue,
                },
                None => None,
            };
            let rows = (part.height as usize).min(height - y);
            let columns = (part.width as usize).min(width - x);
            let unpacked = self.unpack(part.data, (columns, rows), part.sample.is_some())?;
            if unpacked.rows < rows || !unpacked.is_whole {
                damaged = true;
                if !self.settings.tolerant {
                    return Err(match layout.info.compression {
                        Compression::None => DecodeError::Truncated,
                        _ => DecodeError::Invalid("compressed data"),
                    });
                }
            }
            let row_length = unpacked.data.len() / unpacked.rows.max(1);
            for (row, bytes) in unpacked.data.chunks(row_length.max(1)).enumerate() {
                line.clear();
                read_row(bytes, unpacked.stored, &mut line);
                let to = &mut out[((y + row) * width + x) * count..][..columns * count];
                let step = layout.info.samples_per_pixel as usize;
                if let Some(place) = place {
                    let to = to.iter_mut().skip(place).step_by(count);
                    to.zip(&line).for_each(|(to, from)| *to = *from);
                } else if step == count {
                    to.copy_from_slice(&line[..to.len()]);
                } else {
                    for (to, from) in to.chunks_exact_mut(count).zip(line.chunks_exact(step)) {
                        to.iter_mut().zip(&wanted).for_each(|(to, &sample)| *to = from[sample]);
                    }
                }
            }
        }
        Ok((turn(out, width, height, count, layout.info.orientation), damaged))
    }

    /// Decompresses the first rows of a part. `needed` is how many columns and rows of it are in
    /// the image.
    fn unpack<'b>(
        &self,
        data: &'b [u8],
        needed: (usize, usize),
        is_planar: bool,
    ) -> Result<Unpacked<'b>, DecodeError> {
        let layout = self.layout;
        let info = &layout.info;
        let (columns, rows) = (layout.part_width as usize, needed.1);
        let samples = if is_planar { 1 } else { info.samples_per_pixel as usize };
        let bits = info.bits_per_sample as usize;
        let mut stored =
            Stored { bits, format: info.sample_format, little_endian: self.bytes.little_endian };

        let subsampling = match layout.ycbcr.subsampling {
            _ if info.color != Color::YCbCr => (1, 1),
            // The data itself says it.
            _ if info.compression == Compression::Jpeg2000 => (1, 1),
            (x @ (1 | 2 | 4), y @ (1 | 2 | 4)) => (x, y),
            _ => return Err(DecodeError::Invalid("subsampling")),
        };
        let is_subsampled = subsampling != (1, 1);
        if is_subsampled && samples != 3 {
            return Err(DecodeError::Unsupported("subsampling with separate samples or alpha"));
        }
        // Several rows of the image are together in one of these if there is subsampling.
        let (row_length, row_count) = if is_subsampled {
            let (x, y) = subsampling;
            (columns.div_ceil(x) as u128 * (x * y + 2) as u128, rows.div_ceil(y))
        } else {
            ((columns as u128 * (samples * bits) as u128).div_ceil(8), rows)
        };
        let size = row_length * row_count as u128;
        if size > self.settings.max_bytes as u128 {
            return Err(DecodeError::TooLarge);
        }
        let (row_length, size) = (row_length as usize, size as usize);

        if info.compression == Compression::Jpeg2000 {
            stored.little_endian = false;
            let (data, rows, is_whole) = self.jpeg2000(data, needed, samples, row_length)?;
            return Ok(Unpacked { data: Cow::Owned(data), rows, is_whole, stored });
        }

        let data = if layout.lowest_bit_first {
            let length = match info.compression {
                Compression::None => data.len().min(size),
                _ => data.len(),
            };
            Cow::Owned(data[..length].iter().map(|byte| byte.reverse_bits()).collect())
        } else {
            Cow::Borrowed(data)
        };
        let fax = |kind| {
            if samples * bits != 1 {
                return Err(DecodeError::Invalid("fax compression of more than one bit"));
            }
            let (pixels, is_whole) = fax::decode(&data, kind, columns, rows);
            Ok((Cow::Owned(pixels), is_whole))
        };
        let (mut data, is_whole) = match info.compression {
            Compression::None => (data, true),
            Compression::PackBits => (Cow::Owned(compression::pack_bits(&data, size)), true),
            Compression::Lzw => (Cow::Owned(compression::lzw(&data, size)), true),
            Compression::Deflate => (Cow::Owned(flate::decode(&data, size)), true),
            Compression::FaxRunLengths => fax(fax::Kind::Aligned(layout.fax_alignment))?,
            Compression::FaxGroup3 if layout.is_two_dimensional => {
                fax(fax::Kind::Group3TwoDimensional)?
            }
            Compression::FaxGroup3 => fax(fax::Kind::Group3)?,
            Compression::FaxGroup4 => fax(fax::Kind::Group4)?,
            _ => return Err(DecodeError::Unsupported("this compression")),
        };
        // Rows that are not whole are left out.
        let found = (data.len() / row_length).min(row_count);
        match &mut data {
            Cow::Borrowed(data) => *data = &data[..found * row_length],
            Cow::Owned(data) => data.truncate(found * row_length),
        }

        // Other compressions have none, whatever the file says.
        if matches!(info.compression, Compression::Lzw | Compression::Deflate) {
            let is_float = info.sample_format == SampleFormat::Float;
            match layout.predictor {
                0 | 1 => {}
                _ if is_subsampled => {
                    return Err(DecodeError::Unsupported("prediction with subsampling"))
                }
                2 if bits.is_multiple_of(8) => {
                    for row in data.to_mut().chunks_exact_mut(row_length) {
                        undo_differences(row, samples, stored);
                    }
                }
                3 if is_float => {
                    for row in data.to_mut().chunks_exact_mut(row_length) {
                        undo_float_differences(row, samples, bits);
                    }
                    stored.little_endian = false;
                }
                _ => return Err(DecodeError::Unsupported("this kind of prediction")),
            }
        }
        if is_subsampled {
            let rows = rows.min(found * subsampling.1);
            let data = Cow::Owned(spread(&data, columns, rows, subsampling));
            return Ok(Unpacked { data, rows, is_whole, stored });
        }
        Ok(Unpacked { data, rows: found, is_whole, stored })
    }

    /// Decompresses a part with JPEG 2000, and returns rows, their number, and whether none of
    /// them is damaged. Samples have the highest bit first. YCbCr becomes RGB.
    fn jpeg2000(
        &self,
        data: &[u8],
        (columns, rows): (usize, usize),
        samples: usize,
        row_length: usize,
    ) -> Result<(Vec<u8>, usize, bool), DecodeError> {
        let layout = self.layout;
        let is_ycbcr = layout.info.color == Color::YCbCr;
        if is_ycbcr && samples < 3 {
            return Err(DecodeError::Unsupported("YCbCr with separate samples"));
        }
        let size = (layout.part_width, layout.part_height);
        let image = match Components::decode(data, samples, size, self.settings) {
            Err(error @ (DecodeError::Unsupported(_) | DecodeError::TooLarge)) => {
                return Err(error)
            }
            Err(_) if self.settings.tolerant => return Ok((Vec::new(), 0, false)),
            Err(DecodeError::UnknownFormat) => return Err(DecodeError::Invalid("compressed data")),
            image => image?,
        };
        let rows = rows.min(image.height);
        let bits = layout.info.bits_per_sample as usize;
        let mut out = vec![0; rows * row_length];
        for (y, out) in out.chunks_exact_mut(row_length).enumerate() {
            for sample in 0..samples {
                for (x, value) in image.row(sample, y).enumerate() {
                    let start = (x * samples + sample) * bits;
                    if bits == 8 {
                        out[start / 8] = value as u8;
                        continue;
                    }
                    let end = (start + bits).next_multiple_of(8);
                    let value = value as u128 & ((1 << bits) - 1);
                    let bytes = (value << (end - start - bits)).to_be_bytes();
                    let to = &mut out[start / 8..end / 8];
                    let from = &bytes[bytes.len() - to.len()..];
                    to.iter_mut().zip(from).for_each(|(to, from)| *to |= from);
                }
            }
        }
        if is_ycbcr && !image.mixes_colors {
            layout.ycbcr.to_rgb(&mut out, samples);
        }
        let is_whole = !image.damaged && image.width >= columns;
        Ok((out, rows, is_whole))
    }
}

/// The rows of a part that could be decompressed.
struct Unpacked<'a> {
    data: Cow<'a, [u8]>,
    rows: usize,
    /// Whether none of them is known to be wrong.
    is_whole: bool,
    stored: Stored,
}

/// Gives each pixel its own differences of color.
fn spread(data: &[u8], columns: usize, rows: usize, (x, y): (usize, usize)) -> Vec<u8> {
    let mut out = vec![0; columns * rows * 3];
    let unit = x * y + 2;
    let row_length = columns.div_ceil(x) * unit;
    for (row, to) in out.chunks_exact_mut(columns * 3).enumerate() {
        let units = data[row / y * row_length..][..row_length].chunks_exact(unit);
        let first = row % y * x;
        for (unit, to) in units.zip(to.chunks_mut(x * 3)) {
            for (pixel, brightness) in to.as_chunks_mut::<3>().0.iter_mut().zip(&unit[first..]) {
                pixel.copy_from_slice(&[*brightness, unit[x * y], unit[x * y + 1]]);
            }
        }
    }
    out
}

impl YCbCr {
    /// `count` is the number of samples of a pixel, with alpha.
    fn to_rgb(&self, samples: &mut [u8], count: usize) {
        let [red, green, blue] = self.coefficients;
        let [y_black, y_white, cb_zero, cb_end, cr_zero, cr_end] = self.range;
        let y_scale = 255.0 / (y_white - y_black);
        let cb_scale = 127.0 / (cb_end - cb_zero) * (2.0 - 2.0 * blue);
        let cr_scale = 127.0 / (cr_end - cr_zero) * (2.0 - 2.0 * red);
        for pixel in samples.chunks_exact_mut(count) {
            let y = (pixel[0] as f32 - y_black) * y_scale;
            let b = y + (pixel[1] as f32 - cb_zero) * cb_scale;
            let r = y + (pixel[2] as f32 - cr_zero) * cr_scale;
            let g = (y - blue * b - red * r) / green;
            pixel[..3].copy_from_slice(&[r, g, b].map(|value| (value + 0.5) as u8));
        }
    }
}

/// Turns an image as Exif orientations say. `count` is the number of samples of a pixel.
fn turn<T: Copy>(
    samples: Vec<T>,
    width: usize,
    height: usize,
    count: usize,
    orientation: u8,
) -> Vec<T> {
    if orientation == 1 {
        return samples;
    }
    let mut out = Vec::with_capacity(samples.len());
    let mut push = |x: usize, y: usize| {
        out.extend_from_slice(&samples[(y * width + x) * count..][..count]);
    };
    if orientation < 5 {
        for y in 0..height {
            let y = if matches!(orientation, 3 | 4) { height - 1 - y } else { y };
            for x in 0..width {
                push(if matches!(orientation, 2 | 3) { width - 1 - x } else { x }, y);
            }
        }
    } else {
        for x in 0..width {
            let x = if matches!(orientation, 7 | 8) { width - 1 - x } else { x };
            for y in 0..height {
                push(x, if matches!(orientation, 6 | 7) { height - 1 - y } else { y });
            }
        }
    }
    out
}
