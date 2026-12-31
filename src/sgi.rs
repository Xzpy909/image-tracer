//! The images of Silicon Graphics (IRIS), with names such as `.sgi`, `.rgb` and `.bw`.

use crate::{Channels, DecodeError, Image, Samples};

const HEADER: usize = 512;

pub(crate) fn is_sgi(file: &[u8]) -> bool {
    matches!(file, [0x01, 0xDA, 0 | 1, 1 | 2, 0, 1..=3, ..])
}

/// Everything about an image except its pixels.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Info {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Samples per pixel as stored. Those after the fourth are left out of the image.
    pub samples_per_pixel: u16,
    /// Bits per sample: 8 or 16.
    pub bits_per_sample: u8,
    /// Whether the pixels are compressed with run lengths.
    pub run_lengths: bool,
    /// The name of the image, usually empty.
    pub name: Vec<u8>,
}

decoder! {
    /// Decodes an SGI file held in memory.
}

impl Decoder<'_> {
    /// Reads everything but the pixels.
    pub fn read_info(&self) -> Result<Info, DecodeError> {
        if !is_sgi(self.file) {
            return Err(DecodeError::UnknownFormat);
        }
        let header: &[u8; HEADER] = self.file.first_chunk().ok_or(DecodeError::Truncated)?;
        let u16_at = |at: usize| u16::from_be_bytes([header[at], header[at + 1]]);
        let dimensions = u16_at(4);
        let width = u16_at(6) as u32;
        // Those that are not used can have any number.
        let height = if dimensions >= 2 { u16_at(8) as u32 } else { 1 };
        let samples_per_pixel = if dimensions >= 3 { u16_at(10) } else { 1 };
        if width == 0 || height == 0 || samples_per_pixel == 0 {
            return Err(DecodeError::Invalid("image dimensions"));
        }
        // Colors in a palette, or packed into 8 bits. They were obsolete from the beginning.
        if header[104..108] != [0; 4] {
            return Err(DecodeError::Unsupported("obsolete colors"));
        }
        let name = &header[24..104];
        let length = name.iter().position(|&byte| byte == 0).unwrap_or(name.len());
        Ok(Info {
            width,
            height,
            samples_per_pixel,
            bits_per_sample: header[3] * 8,
            run_lengths: header[2] == 1,
            name: name[..length].to_vec(),
        })
    }

    /// Decodes the image.
    pub fn decode(&self) -> Result<Image, DecodeError> {
        let info = self.read_info()?;
        let channels = match info.samples_per_pixel {
            1 => Channels::Gray,
            2 => Channels::GrayAlpha,
            3 => Channels::Rgb,
            _ => Channels::Rgba,
        };
        let bytes = info.bits_per_sample as usize / 8;
        let count = self.settings.samples(info.width, info.height, channels.count(), bytes)?;
        let (samples, result) = if bytes == 1 {
            let (samples, result) = self.read(&info, channels, count, |[sample]: [u8; 1]| sample);
            (Samples::U8(samples), result)
        } else {
            let (samples, result) = self.read(&info, channels, count, u16::from_be_bytes);
            (Samples::U16(samples), result)
        };
        let damaged = self.settings.check(result)?;
        let image = Image::new(info.width, info.height, channels, samples);
        Ok(Image { damaged, ..image })
    }

    /// `N` is the number of bytes in a sample.
    fn read<T: Copy + Default, const N: usize>(
        &self,
        info: &Info,
        channels: Channels,
        count: usize,
        convert: impl Fn([u8; N]) -> T,
    ) -> (Vec<T>, Result<(), DecodeError>) {
        let (width, height) = (info.width as usize, info.height as usize);
        let step = channels.count();
        // Without this, short files could need a lot of memory.
        let table = height * info.samples_per_pixel as usize;
        let smallest = if info.run_lengths { table * 8 } else { width * height * N };
        let mut result = Ok(());
        if self.file.len() - HEADER < smallest {
            result = Err(DecodeError::Truncated);
            if !self.settings.tolerant {
                return (Vec::new(), result);
            }
        }
        let u32_at = |index: usize| {
            let number = self.file.get(HEADER + index * 4..)?.first_chunk()?;
            Some(u32::from_be_bytes(*number) as usize)
        };
        let mut out = vec![T::default(); count];
        // The channels are apart from each other, with the rows from bottom to top.
        for channel in 0..step {
            for (y, row) in out.chunks_exact_mut(width * step).rev().enumerate() {
                let row = row[channel..].iter_mut().step_by(step);
                let index = channel * height + y;
                let is_complete = if info.run_lengths {
                    // The table of the lengths follows that of the starts.
                    match (u32_at(index), u32_at(table + index)) {
                        (Some(start), Some(length)) => {
                            let data = self.file.get(start..).unwrap_or_default();
                            let data = &data[..length.min(data.len())];
                            read_run_lengths(data.as_chunks().0, row, &convert)
                        }
                        _ => false,
                    }
                } else {
                    let start = HEADER + index * width * N;
                    let data = self.file.get(start..).unwrap_or_default().as_chunks().0;
                    row.zip(data).map(|(to, &sample)| *to = convert(sample)).count() == width
                };
                if !is_complete {
                    result = Err(DecodeError::Truncated);
                }
            }
        }
        (out, result)
    }
}

/// Fills a row, and tells whether there was enough for it.
fn read_run_lengths<'a, T: Copy + 'a, const N: usize>(
    data: &[[u8; N]],
    mut row: impl ExactSizeIterator<Item = &'a mut T>,
    convert: impl Fn([u8; N]) -> T,
) -> bool {
    let mut data = data.iter();
    while row.len() > 0 {
        let Some(packet) = data.next().map(|packet| packet[N - 1]) else { return false };
        let length = (packet & 127) as usize;
        if length == 0 {
            return false;
        }
        if packet >= 128 {
            let wanted = length.min(row.len());
            let found = data.by_ref().take(length).zip(row.by_ref().take(wanted));
            if found.map(|(&sample, to)| *to = convert(sample)).count() < wanted {
                return false;
            }
        } else {
            let Some(&sample) = data.next() else { return false };
            row.by_ref().take(length).for_each(|to| *to = convert(sample));
        }
    }
    true
}
