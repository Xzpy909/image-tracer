//! What a directory says about its image, and where the strips or tiles are.

use super::directory::{Bytes, Directory};
use super::{Alpha, Color, Compression, Info, PageKind, Part, SampleFormat};
use crate::DecodeError;

// Tags.
const NEW_SUBFILE_TYPE: u16 = 254;
const SUBFILE_TYPE: u16 = 255;
const WIDTH: u16 = 256;
const HEIGHT: u16 = 257;
const BITS_PER_SAMPLE: u16 = 258;
const COMPRESSION: u16 = 259;
const PHOTOMETRIC: u16 = 262;
const FILL_ORDER: u16 = 266;
const STRIP_OFFSETS: u16 = 273;
const ORIENTATION: u16 = 274;
const SAMPLES_PER_PIXEL: u16 = 277;
const ROWS_PER_STRIP: u16 = 278;
const STRIP_BYTE_COUNTS: u16 = 279;
const X_RESOLUTION: u16 = 282;
const Y_RESOLUTION: u16 = 283;
const PLANAR_CONFIGURATION: u16 = 284;
const T4_OPTIONS: u16 = 292;
const RESOLUTION_UNIT: u16 = 296;
const PREDICTOR: u16 = 317;
const COLOR_MAP: u16 = 320;
const TILE_WIDTH: u16 = 322;
const TILE_LENGTH: u16 = 323;
const TILE_OFFSETS: u16 = 324;
const TILE_BYTE_COUNTS: u16 = 325;
const INK_SET: u16 = 332;
const EXTRA_SAMPLES: u16 = 338;
const SAMPLE_FORMAT: u16 = 339;
pub(crate) const JPEG_TABLES: u16 = 347;
const YCBCR_COEFFICIENTS: u16 = 529;
const YCBCR_SUBSAMPLING: u16 = 530;
const REFERENCE_BLACK_WHITE: u16 = 532;
const ICC_PROFILE: u16 = 34675;

pub(crate) struct Layout {
    pub info: Info,
    /// As stored, before the image is turned.
    pub width: u32,
    pub height: u32,
    pub part_width: u32,
    /// The last strip can have fewer rows.
    pub part_height: u32,
    is_tiled: bool,
    /// Whether each sample of the pixels has parts of its own.
    pub is_planar: bool,
    /// How many samples have a meaning as color.
    pub color_samples: usize,
    /// Which sample of a pixel is alpha.
    pub alpha_sample: Option<usize>,
    pub predictor: u64,
    /// Whether the lowest bit of the bytes in the file comes first.
    pub lowest_bit_first: bool,
    pub is_two_dimensional: bool,
    /// Rows of [`Compression::FaxRunLengths`] start at multiples of this many bits.
    pub fax_alignment: usize,
    /// All red samples, then green and blue.
    pub palette: Vec<u16>,
    pub ycbcr: YCbCr,
    pub offsets: Vec<u64>,
    lengths: Vec<u64>,
}

/// The details of [`Color::YCbCr`].
pub(crate) struct YCbCr {
    /// How many pixels share the differences of color, in width and height.
    pub subsampling: (usize, usize),
    /// How much red, green and blue add to the brightness.
    pub coefficients: [f32; 3],
    /// The numbers for black and white, for each of the three samples.
    pub range: [f32; 6],
}

pub(crate) fn kind(directory: &Directory) -> PageKind {
    let flags = directory.number(NEW_SUBFILE_TYPE).unwrap_or(0);
    if flags & 4 != 0 {
        PageKind::Mask
    } else if flags & 1 != 0 || directory.number(SUBFILE_TYPE) == Some(2) {
        PageKind::Reduced
    } else {
        PageKind::Full
    }
}

impl Layout {
    pub fn read(directory: &Directory) -> Result<Layout, DecodeError> {
        let number = |tag, default| directory.number(tag).unwrap_or(default);
        let dimension = |tag| match directory.number(tag).map(u32::try_from) {
            Some(Ok(size @ 1..)) => Ok(size),
            _ => Err(DecodeError::Invalid("image dimensions")),
        };
        let (width, height) = (dimension(WIDTH)?, dimension(HEIGHT)?);

        let samples_per_pixel = match number(SAMPLES_PER_PIXEL, 1) {
            0 => return Err(DecodeError::Invalid("samples per pixel")),
            count => u16::try_from(count).map_err(|_| DecodeError::Invalid("samples per pixel"))?,
        };
        // Some files have more numbers than samples.
        let per_sample = |tag| {
            let mut numbers = directory.numbers(tag);
            numbers.truncate(samples_per_pixel as usize);
            numbers
        };
        let bits = same(per_sample(BITS_PER_SAMPLE), 1)
            .ok_or(DecodeError::Unsupported("samples of different sizes"))?;
        let bits_per_sample = match u8::try_from(bits) {
            Ok(bits @ 1..=64) => bits,
            _ => return Err(DecodeError::Invalid("bits per sample")),
        };
        let sample_format = match same(per_sample(SAMPLE_FORMAT), 1) {
            // 4 means that nothing is known about them.
            Some(1 | 4) => SampleFormat::Unsigned,
            Some(2) => SampleFormat::Signed,
            Some(3) => SampleFormat::Float,
            Some(other) => SampleFormat::Other(other as u16),
            None => return Err(DecodeError::Unsupported("samples of different formats")),
        };
        let compression = match number(COMPRESSION, 1) {
            1 => Compression::None,
            2 | 32771 => Compression::FaxRunLengths,
            3 => Compression::FaxGroup3,
            4 => Compression::FaxGroup4,
            5 => Compression::Lzw,
            6 => Compression::OldJpeg,
            7 => Compression::Jpeg,
            8 | 32946 => Compression::Deflate,
            32773 => Compression::PackBits,
            33003..=33005 | 34712 => Compression::Jpeg2000,
            other => Compression::Other(other as u16),
        };
        let is_fax = matches!(
            compression,
            Compression::FaxRunLengths | Compression::FaxGroup3 | Compression::FaxGroup4
        );
        let color = match directory.number(PHOTOMETRIC) {
            Some(0) => Color::InvertedGray,
            Some(1 | 4) => Color::Gray,
            // Slides from microscopes say RGB, but this compression means something else.
            Some(2) if number(COMPRESSION, 1) == 33003 => Color::YCbCr,
            Some(2) => Color::Rgb,
            Some(3) => Color::Palette,
            Some(5) if number(INK_SET, 1) == 1 => Color::Cmyk,
            Some(6) => Color::YCbCr,
            Some(other) => Color::Other(other as u16),
            // It has to be there, but not all programs write it.
            None if is_fax => Color::InvertedGray,
            None if samples_per_pixel >= 3 => Color::Rgb,
            None => Color::Gray,
        };
        let color_samples = match color {
            Color::Gray | Color::InvertedGray | Color::Palette | Color::Other(_) => 1,
            Color::Rgb | Color::YCbCr => 3,
            Color::Cmyk => 4,
        };
        if (samples_per_pixel as usize) < color_samples {
            return Err(DecodeError::Invalid("samples per pixel"));
        }

        let extra = directory.numbers(EXTRA_SAMPLES);
        // Some programs write 999 for alpha.
        let alpha = extra.iter().position(|&kind| matches!(kind, 1 | 2 | 999));
        let (alpha_sample, alpha) = match alpha {
            Some(i) if color_samples + i < samples_per_pixel as usize => {
                let is_straight = extra[i] != 1;
                let alpha = if is_straight { Alpha::Straight } else { Alpha::Premultiplied };
                (Some(color_samples + i), alpha)
            }
            // Files that do not say what the fourth sample is mean alpha.
            None if extra.is_empty() && color == Color::Rgb && samples_per_pixel == 4 => {
                (Some(3), Alpha::Straight)
            }
            _ => (None, Alpha::None),
        };

        let is_tiled = directory.number(TILE_WIDTH).is_some();
        let (part_width, part_height) = if is_tiled {
            (dimension(TILE_WIDTH)?, dimension(TILE_LENGTH)?)
        } else {
            // Zero and very large numbers mean that there is one strip.
            let rows = number(ROWS_PER_STRIP, 0);
            (width, if rows == 0 { height } else { rows.min(height as u64) as u32 })
        };
        let (offsets, lengths) = if is_tiled && directory.number(TILE_OFFSETS).is_some() {
            (TILE_OFFSETS, TILE_BYTE_COUNTS)
        } else {
            (STRIP_OFFSETS, STRIP_BYTE_COUNTS)
        };

        let orientation = number(ORIENTATION, 1);
        let orientation = if (1..=8).contains(&orientation) { orientation as u8 } else { 1 };
        let is_turned = orientation >= 5;
        let resolution = |tag| {
            let value = *directory.fractions(tag).first()?;
            let unit = match number(RESOLUTION_UNIT, 2) {
                2 => 1.0,
                3 => 2.54,
                _ => return None,
            };
            Some(value * unit).filter(|dpi| dpi.is_finite() && *dpi > 0.0)
        };
        let dpi = resolution(X_RESOLUTION).zip(resolution(Y_RESOLUTION));
        let dpi = dpi.map(|(x, y)| if is_turned { (y, x) } else { (x, y) });

        Ok(Layout {
            info: Info {
                width: if is_turned { height } else { width },
                height: if is_turned { width } else { height },
                kind: kind(directory),
                color,
                bits_per_sample,
                sample_format,
                samples_per_pixel,
                alpha,
                compression,
                orientation,
                dpi,
                icc_profile: directory.data(ICC_PROFILE).map(<[u8]>::to_vec),
            },
            width,
            height,
            part_width,
            part_height,
            is_tiled,
            is_planar: number(PLANAR_CONFIGURATION, 1) == 2 && samples_per_pixel > 1,
            color_samples,
            alpha_sample,
            predictor: number(PREDICTOR, 1),
            lowest_bit_first: number(FILL_ORDER, 1) == 2,
            is_two_dimensional: number(T4_OPTIONS, 0) & 1 == 1,
            fax_alignment: if number(COMPRESSION, 1) == 2 { 8 } else { 16 },
            palette: directory.numbers(COLOR_MAP).iter().map(|&value| value as u16).collect(),
            ycbcr: YCbCr::read(directory),
            offsets: directory.numbers(offsets),
            lengths: directory.numbers(lengths),
        })
    }

    fn parts_across(&self) -> u64 {
        self.width.div_ceil(self.part_width) as u64
    }

    pub fn part_count(&self) -> u64 {
        let planes = if self.is_planar { self.info.samples_per_pixel as u64 } else { 1 };
        let down = self.height.div_ceil(self.part_height) as u64;
        self.parts_across().saturating_mul(down).saturating_mul(planes)
    }

    /// The part with an index below `part_count`.
    pub fn part<'a>(&self, bytes: &Bytes<'a>, index: u64) -> Part<'a> {
        let (across, down) = (self.parts_across(), self.height.div_ceil(self.part_height) as u64);
        let row = index / across;
        let y = (row % down) as u32 * self.part_height;
        let height =
            if self.is_tiled { self.part_height } else { self.part_height.min(self.height - y) };
        Part {
            x: (index % across) as u32 * self.part_width,
            y,
            width: self.part_width,
            height,
            sample: self.is_planar.then_some((row / down) as u16),
            data: self.data(bytes, index as usize),
        }
    }

    fn data<'a>(&self, bytes: &Bytes<'a>, index: usize) -> &'a [u8] {
        let offset = self.offsets.get(index).map_or(0, |&offset| offset);
        let Some(data) = usize::try_from(offset).ok().and_then(|at| bytes.file.get(at..)) else {
            return &[];
        };
        if offset == 0 {
            return &[];
        }
        // Some files state a wrong length for their only strip, which does not matter if
        // it is not compressed.
        let is_known = self.info.compression == Compression::None && self.part_count() == 1;
        let length = self.lengths.get(index).filter(|_| !is_known).map_or(u64::MAX, |&l| l);
        &data[..data.len().min(usize::try_from(length).unwrap_or(usize::MAX))]
    }
}

/// The number that all of these are, or `None` if they differ.
fn same(numbers: Vec<u64>, default: u64) -> Option<u64> {
    let first = numbers.first().copied().unwrap_or(default);
    numbers.iter().all(|&number| number == first).then_some(first)
}

impl YCbCr {
    fn read(directory: &Directory) -> YCbCr {
        let subsampling = match directory.numbers(YCBCR_SUBSAMPLING)[..] {
            [x, y, ..] => (x as usize, y as usize),
            _ => (2, 2),
        };
        let coefficients = match directory.fractions(YCBCR_COEFFICIENTS)[..] {
            [r, g, b, ..] if g > 0.0 => [r as f32, g as f32, b as f32],
            _ => [0.299, 0.587, 0.114],
        };
        let range = directory.fractions(REFERENCE_BLACK_WHITE);
        let range = match range.first_chunk::<6>() {
            Some(range) if range.chunks(2).all(|r| r[0] < r[1]) => range.map(|v| v as f32),
            _ => [0.0, 255.0, 128.0, 255.0, 128.0, 255.0],
        };
        YCbCr { subsampling, coefficients, range }
    }
}
