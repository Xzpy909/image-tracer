//! QOI, the "Quite OK Image Format".

use crate::{Channels, DecodeError, Image, Samples};

const HEADER: usize = 14;

/// The most pixels that a byte can stand for.
const LONGEST_RUN: usize = 62;

pub(crate) fn is_qoi(file: &[u8]) -> bool {
    file.starts_with(b"qoif")
}

/// Everything about an image except its pixels.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Info {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Whether the file says that there is alpha.
    pub has_alpha: bool,
    /// Whether the colors are linear light instead of sRGB. The decoder does not convert
    /// them.
    pub is_linear: bool,
}

decoder! {
    /// Decodes a QOI file held in memory.
}

impl Decoder<'_> {
    /// Reads everything but the pixels.
    pub fn read_info(&self) -> Result<Info, DecodeError> {
        if !is_qoi(self.file) {
            return Err(DecodeError::UnknownFormat);
        }
        let header: &[u8; HEADER] = self.file.first_chunk().ok_or(DecodeError::Truncated)?;
        let [_, width, height] =
            [0, 4, 8].map(|i| u32::from_be_bytes(std::array::from_fn(|j| header[i + j])));
        if width == 0 || height == 0 {
            return Err(DecodeError::Invalid("image dimensions"));
        }
        let has_alpha = match header[12] {
            3 => false,
            4 => true,
            _ => return Err(DecodeError::Invalid("number of channels")),
        };
        Ok(Info { width, height, has_alpha, is_linear: header[13] == 1 })
    }

    /// Decodes the image.
    pub fn decode(&self) -> Result<Image, DecodeError> {
        let info = self.read_info()?;
        let channels = if info.has_alpha { Channels::Rgba } else { Channels::Rgb };
        let count = self.settings.samples(info.width, info.height, channels.count(), 1)?;
        let data = &self.file[HEADER..];
        let is_short = data.len() < (count / channels.count()).div_ceil(LONGEST_RUN);
        self.settings.check(if is_short { Err(DecodeError::Truncated) } else { Ok(()) })?;

        let mut samples = vec![0; count];
        let is_complete = if info.has_alpha {
            read(data, samples.as_chunks_mut::<4>().0)
        } else {
            read(data, samples.as_chunks_mut::<3>().0)
        };
        let result = is_complete.ok_or(DecodeError::Truncated);
        let damaged = self.settings.check(result)?;
        let image = Image::new(info.width, info.height, channels, Samples::U8(samples));
        Ok(Image { damaged, ..image })
    }
}

/// Fills the pixels. Returns `None` if the data ends before that.
fn read<const N: usize>(data: &[u8], pixels: &mut [[u8; N]]) -> Option<()> {
    let mut data = data.iter().copied();
    let mut recent = [[0u8; 4]; 64];
    let mut pixel = [0, 0, 0, 255];
    let mut pixels = pixels.iter_mut();
    while pixels.len() > 0 {
        let byte = data.next()?;
        let low = byte & 63;
        let mut run = 0;
        match byte {
            0xFE => pixel = [data.next()?, data.next()?, data.next()?, pixel[3]],
            0xFF => pixel = [data.next()?, data.next()?, data.next()?, data.next()?],
            _ => match byte >> 6 {
                0 => pixel = recent[low as usize],
                1 => {
                    for (i, sample) in pixel[..3].iter_mut().enumerate() {
                        let change = byte >> (4 - 2 * i) & 3;
                        *sample = sample.wrapping_add(change).wrapping_sub(2);
                    }
                }
                2 => {
                    // The others change almost as green does.
                    let green = low.wrapping_sub(32);
                    let others = data.next()?;
                    let changes = [others >> 4, 8, others & 15];
                    for (sample, change) in pixel.iter_mut().zip(changes) {
                        *sample = sample.wrapping_add(green).wrapping_add(change).wrapping_sub(8);
                    }
                }
                _ => run = low as usize,
            },
        }
        let [r, g, b, a] = pixel.map(usize::from);
        recent[(r * 3 + g * 5 + b * 7 + a * 11) % 64] = pixel;
        for to in pixels.by_ref().take(run + 1) {
            to.copy_from_slice(&pixel[..N]);
        }
    }
    Some(())
}
