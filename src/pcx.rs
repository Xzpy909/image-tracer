//! PCX, and DCX, which is several PCX images in one file.

use crate::{Channels, DecodeError, Image, Samples};

const HEADER: usize = 128;

/// The colors of old graphics cards, for files that have none.
const STANDARD: [[u8; 3]; 16] = [
    [0, 0, 0],
    [0, 0, 170],
    [0, 170, 0],
    [0, 170, 170],
    [170, 0, 0],
    [170, 0, 170],
    [170, 85, 0],
    [170, 170, 170],
    [85, 85, 85],
    [85, 85, 255],
    [85, 255, 85],
    [85, 255, 255],
    [255, 85, 85],
    [255, 85, 255],
    [255, 255, 85],
    [255, 255, 255],
];

pub(crate) fn is_pcx(file: &[u8]) -> bool {
    is_dcx(file) || matches!(file, [10, 0 | 2..=5, 0 | 1, 1 | 2 | 4 | 8, ..])
}

fn is_dcx(file: &[u8]) -> bool {
    file.starts_with(&0x3ADE68B1u32.to_le_bytes())
}

/// Everything about an image except its pixels.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Info {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Bits per sample of each plane.
    pub bits_per_sample: u8,
    /// The number of planes. Together, their samples are an index, or a color.
    pub planes: u8,
    /// Whether the pixels are compressed with run lengths.
    pub run_lengths: bool,
    /// The colors that the pixels are indices of. It is empty if they are colors or gray
    /// themselves.
    pub palette: Vec<[u8; 3]>,
}

decoder! {
    /// Decodes a PCX file held in memory. Of a DCX file, this decodes the first image, and
    /// [`dcx_pages`] finds all of them.
}

/// The images in a DCX file. Each is a PCX file of its own.
pub fn dcx_pages(file: &[u8]) -> Result<Vec<&[u8]>, DecodeError> {
    if !is_dcx(file) {
        return Err(DecodeError::UnknownFormat);
    }
    let (table, _) = file[4..].as_chunks();
    let starts = table.iter().take(1023).map(|start| u32::from_le_bytes(*start) as usize);
    let starts: Vec<usize> = starts.take_while(|&start| start != 0).collect();
    let page = |&start: &usize| {
        // An image goes on until the next one in the file.
        let end = starts.iter().copied().filter(|&next| next > start).min();
        file.get(start..end.unwrap_or(file.len()).min(file.len()))
    };
    starts.iter().map(|start| page(start).ok_or(DecodeError::Truncated)).collect()
}

struct Header<'a> {
    info: Info,
    /// The length of a row of one plane.
    row_length: usize,
    pixels: &'a [u8],
}

fn read_header(mut file: &[u8]) -> Result<Header<'_>, DecodeError> {
    if is_dcx(file) {
        file = dcx_pages(file)?.first().ok_or(DecodeError::Invalid("no image"))?;
    }
    if is_dcx(file) || !is_pcx(file) {
        return Err(DecodeError::UnknownFormat);
    }
    let (header, mut pixels) = file.split_first_chunk::<HEADER>().ok_or(DecodeError::Truncated)?;
    let u16_at = |at: usize| u16::from_le_bytes([header[at], header[at + 1]]) as u32;
    let (left, top, right, bottom) = (u16_at(4), u16_at(6), u16_at(8), u16_at(10));
    if right < left || bottom < top {
        return Err(DecodeError::Invalid("image dimensions"));
    }
    let (width, height) = (right - left + 1, bottom - top + 1);
    let (version, bits_per_sample, planes) = (header[1], header[3], header[65]);
    let row_length = u16_at(66) as usize;
    let count = match (bits_per_sample, planes) {
        (1, 1) | (8, 3 | 4) => 0,
        (1, 2..=4) => 1 << planes,
        (2 | 4, 1) => 1 << bits_per_sample,
        (8, 1) => 256,
        _ => return Err(DecodeError::Unsupported("these planes")),
    };
    if row_length < (width as usize * bits_per_sample as usize).div_ceil(8) {
        return Err(DecodeError::Invalid("length of a row"));
    }
    let palette = match count {
        256 => match pixels.split_last_chunk::<769>() {
            Some((rest, [12, colors @ ..])) => {
                pixels = rest;
                colors.as_chunks().0.to_vec()
            }
            // The values are gray.
            _ => Vec::new(),
        },
        // Version 3 has no colors in the header.
        _ if version == 3 => STANDARD[..count].to_vec(),
        _ => header[16..64].as_chunks().0[..count].to_vec(),
    };
    let run_lengths = header[2] == 1;
    let info = Info { width, height, bits_per_sample, planes, run_lengths, palette };
    Ok(Header { info, row_length, pixels })
}

impl Decoder<'_> {
    /// Reads everything but the pixels.
    pub fn read_info(&self) -> Result<Info, DecodeError> {
        Ok(read_header(self.file)?.info)
    }

    /// Decodes the image.
    pub fn decode(&self) -> Result<Image, DecodeError> {
        let Header { info, row_length, pixels } = read_header(self.file)?;
        let planes = info.planes as usize;
        let channels = match (info.bits_per_sample, planes) {
            (8, 4) => Channels::Rgba,
            (8, 3) => Channels::Rgb,
            _ if info.palette.is_empty() => Channels::Gray,
            _ => Channels::Rgb,
        };
        let count = self.settings.samples(info.width, info.height, channels.count(), 1)?;
        // The rows can be much longer than the image is wide.
        let height = info.height as usize;
        let length = self.settings.samples(row_length as u32, info.height, planes, 1)?;

        // Two bytes stand for up to 63.
        let is_short = info.run_lengths && pixels.len() < length / 32;
        self.settings.check(if is_short { Err(DecodeError::Truncated) } else { Ok(()) })?;
        let unpacked;
        let stored = if info.run_lengths {
            unpacked = read_run_lengths(pixels, length);
            &unpacked[..]
        } else {
            &pixels[..length.min(pixels.len())]
        };
        let is_complete = stored.len() == length;
        let result = if is_complete { Ok(()) } else { Err(DecodeError::Truncated) };
        let damaged = self.settings.check(result)?;

        let mut samples = vec![0; count];
        let rows = samples.chunks_exact_mut(count / height);
        for (to, row) in rows.zip(stored.chunks(row_length * planes)) {
            let row = row.chunks(row_length);
            if info.bits_per_sample == 8 && planes > 1 {
                for (channel, plane) in row.enumerate() {
                    let to = to[channel..].iter_mut().step_by(planes);
                    to.zip(plane).for_each(|(to, &sample)| *to = sample);
                }
                continue;
            }
            let mut indices = vec![0; info.width as usize];
            for (plane, data) in row.enumerate() {
                let bits = info.bits_per_sample;
                let mask = (1u16 << bits).wrapping_sub(1) as u8;
                let values = data
                    .iter()
                    .flat_map(|&byte| (1..=8 / bits).map(move |i| byte >> (8 - bits * i) & mask));
                indices.iter_mut().zip(values).for_each(|(to, value)| *to |= value << plane);
            }
            if channels == Channels::Gray {
                let scale = if info.bits_per_sample == 1 { 255 } else { 1 };
                to.iter_mut().zip(indices).for_each(|(to, value)| *to = value * scale);
            } else {
                let to = to.as_chunks_mut().0.iter_mut();
                to.zip(indices).for_each(|(to, index)| *to = info.palette[index as usize]);
            }
        }
        let image = Image::new(info.width, info.height, channels, Samples::U8(samples));
        Ok(Image { damaged, ..image })
    }
}

/// Returns up to `length` bytes, fewer if the data ends early. Runs can go on in the next
/// row, although the format advises against it.
fn read_run_lengths(data: &[u8], length: usize) -> Vec<u8> {
    let mut data = data.iter().copied();
    let mut out = Vec::with_capacity(length);
    while out.len() < length {
        let Some(byte) = data.next() else { break };
        if byte < 0xC0 {
            out.push(byte);
            continue;
        }
        let Some(value) = data.next() else { break };
        let end = (out.len() + (byte & 63) as usize).min(length);
        out.resize(end, value);
    }
    out
}
