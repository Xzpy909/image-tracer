//! Reading everything before the pixels.
//!
//! A file header of 14 bytes says where the pixels start. The header after it
//! comes in many versions, told apart by their length.

use super::info::*;
use crate::DecodeError;

const FILE_HEADER: usize = 14;

pub(crate) struct Header {
    pub info: Info,
    /// Where the pixels start in the file.
    pub pixels: usize,
}

/// Little-endian numbers at fixed places. Those after the end are zero.
struct Fields<'a>(&'a [u8]);

impl Fields<'_> {
    fn u16(&self, at: usize) -> u16 {
        self.bytes(at).map_or(0, u16::from_le_bytes)
    }

    fn u32(&self, at: usize) -> u32 {
        self.bytes(at).map_or(0, u32::from_le_bytes)
    }

    /// Short headers leave out fields, which are then zero.
    fn bytes<const N: usize>(&self, at: usize) -> Option<[u8; N]> {
        self.0.get(at..)?.first_chunk().copied()
    }
}

pub(crate) fn read(file: &[u8]) -> Result<Header, DecodeError> {
    let start = match file {
        // An OS/2 bitmap array holds versions of an image for different
        // screens. The first one follows its header.
        [b'B', b'A', ..] => FILE_HEADER,
        _ => 0,
    };
    let Some(file_header) = file.get(start..).filter(|f| !f.is_empty()) else {
        return Err(if start > 0 { DecodeError::Truncated } else { DecodeError::UnknownFormat });
    };
    if !file_header.starts_with(b"BM") {
        let cut_off = file_header == b"B";
        return Err(if cut_off { DecodeError::Truncated } else { DecodeError::UnknownFormat });
    }
    let file_header = file_header.first_chunk::<FILE_HEADER>().ok_or(DecodeError::Truncated)?;
    let stated_start = Fields(file_header).u32(10) as usize;
    read_dib(file, start + FILE_HEADER, stated_start)
}

/// Reads the header at `start`, which is what a file has after its file header.
/// Icons have only this part. `stated_start` is where the pixels are said to start
/// in the file, or 0.
pub(crate) fn read_dib(
    file: &[u8],
    start: usize,
    stated_start: usize,
) -> Result<Header, DecodeError> {
    let rest = file.get(start..).ok_or(DecodeError::Truncated)?;
    let size = rest.first_chunk().map(|b| u32::from_le_bytes(*b)).ok_or(DecodeError::Truncated)?;
    let size = size as usize;
    if !(size == 12 || size >= 16) {
        return Err(DecodeError::Invalid("header length"));
    }
    let fields = Fields(rest.get(..size).ok_or(DecodeError::Truncated)?);

    let is_core = size == 12;
    // Version 2 of OS/2, whose header can end after any field.
    let is_os2 = size <= 64 && !matches!(size, 12 | 40 | 52 | 56);
    let (width, height, bits) = if is_core {
        (fields.u16(4) as i32, fields.u16(6) as i32, fields.u16(10))
    } else {
        (fields.u32(4) as i32, fields.u32(8) as i32, fields.u16(14))
    };
    if width <= 0 || height == 0 {
        return Err(DecodeError::Invalid("image dimensions"));
    }
    let method = if is_core { 0 } else { fields.u32(16) };
    let (compression, has_masks) = compression(method, bits, is_os2)?;

    // Colors or masks follow the header.
    let mut after_header = start + size;
    let mut masks = match bits {
        16 => Some(Masks { red: 0x7C00, green: 0x3E0, blue: 0x1F, alpha: 0 }),
        32 => Some(Masks { red: 0xFF0000, green: 0xFF00, blue: 0xFF, alpha: 0 }),
        _ => None,
    };
    if has_masks {
        let (at, has_alpha) = if size == 40 {
            let has_alpha = method == 6;
            after_header += if has_alpha { 16 } else { 12 };
            (Fields(rest.get(40..).unwrap_or_default()), has_alpha)
        } else {
            (Fields(&fields.0[40..]), size >= 56)
        };
        if file.len() < after_header {
            return Err(DecodeError::Truncated);
        }
        let alpha = if has_alpha { at.u32(12) } else { 0 };
        let found = Masks { red: at.u32(0), green: at.u32(4), blue: at.u32(8), alpha };
        check_masks(&found, bits)?;
        masks = Some(found);
    }

    let color_bytes = if is_core { 3 } else { 4 };
    let colors_used = if is_core { 0 } else { fields.u32(32) as usize };
    let most_colors = if bits <= 8 { 1 << bits } else { 0 };
    let colors = if colors_used == 0 { most_colors } else { colors_used };
    // Some files do not say where the pixels start, or say something impossible.
    let pixels = if stated_start >= after_header {
        stated_start
    } else {
        after_header.saturating_add(colors.saturating_mul(color_bytes))
    };
    let mut palette = Vec::new();
    if bits <= 8 {
        // Some palettes are shorter than they should be, and pixels follow.
        let length = (pixels - after_header).min(colors.min(most_colors) * color_bytes);
        let table = file.get(after_header..).and_then(|rest| rest.get(..length));
        let colors = table.ok_or(DecodeError::Truncated)?.chunks_exact(color_bytes);
        palette.extend(colors.map(|color| [color[2], color[1], color[0]]));
        if palette.is_empty() {
            return Err(DecodeError::Invalid("no palette"));
        }
    }

    let density = (fields.u32(24), fields.u32(28));
    let is_density = !is_core && [density.0, density.1].iter().all(|n| (1..1 << 31).contains(n));
    let info = Info {
        width: width as u32,
        height: height.unsigned_abs(),
        bits_per_pixel: bits as u8,
        compression,
        top_down: height < 0,
        palette,
        masks,
        pixels_per_metre: is_density.then_some(density),
        color_space: color_space(&fields, rest),
    };
    Ok(Header { info, pixels })
}

/// Checks the compression method, and tells whether the file has masks.
fn compression(method: u32, bits: u16, is_os2: bool) -> Result<(Compression, bool), DecodeError> {
    let unsupported = |what| Err(DecodeError::Unsupported(what));
    let (compression, has_masks, allowed): (_, _, &[u16]) = match method {
        0 => (Compression::None, false, &[1, 2, 4, 8, 16, 24, 32]),
        1 => (Compression::Rle8, false, &[8]),
        2 => (Compression::Rle4, false, &[4]),
        3 if is_os2 => return unsupported("Huffman compression"),
        4 if is_os2 => (Compression::Rle24, false, &[24]),
        3 | 6 if !is_os2 => (Compression::None, true, &[16, 32]),
        4 => return unsupported("embedded JPEG"),
        5 => return unsupported("embedded PNG"),
        11..=13 => return unsupported("CMYK colors"),
        _ => return Err(DecodeError::Invalid("compression method")),
    };
    if !allowed.contains(&bits) {
        return Err(DecodeError::Invalid("bits per pixel"));
    }
    Ok((compression, has_masks))
}

fn check_masks(masks: &Masks, bits: u16) -> Result<(), DecodeError> {
    let mut seen = if bits == 16 { 0xFFFF_0000 } else { 0 };
    for mask in [masks.red, masks.green, masks.blue, masks.alpha] {
        let is_one_run =
            mask == 0 || (mask >> mask.trailing_zeros()).trailing_ones() == mask.count_ones();
        if !is_one_run || mask & seen != 0 {
            return Err(DecodeError::Invalid("color masks"));
        }
        seen |= mask;
    }
    if masks.red | masks.green | masks.blue == 0 {
        return Err(DecodeError::Invalid("color masks"));
    }
    Ok(())
}

/// Versions 4 and 5 of the Windows header have one. `dib` starts at that header.
fn color_space(fields: &Fields, dib: &[u8]) -> Option<ColorSpace> {
    if fields.0.len() < 108 {
        return None;
    }
    match &fields.u32(56).to_be_bytes() {
        b"sRGB" | b"Win " => Some(ColorSpace::Srgb),
        [0, 0, 0, 0] => {
            let numbers = |at| std::array::from_fn(|i| fields.u32(at + 4 * i));
            let primaries = [60, 72, 84].map(numbers);
            let gamma = numbers(96);
            // Many writers leave all of this empty.
            let is_stated = gamma != [0; 3] && primaries != [[0; 3]; 3];
            is_stated.then_some(ColorSpace::Calibrated { primaries, gamma })
        }
        b"MBED" if fields.0.len() >= 124 => {
            let (start, length) = (fields.u32(112) as usize, fields.u32(116) as usize);
            let profile = dib.get(start..start.checked_add(length)?)?;
            (!profile.is_empty()).then(|| ColorSpace::Icc(profile.to_vec()))
        }
        _ => None,
    }
}
