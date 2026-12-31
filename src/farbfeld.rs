//! Farbfeld, a format without compression that always has 16 bits and alpha.

use crate::{Channels, DecodeError, Image, Samples};

const HEADER: usize = 16;

pub(crate) fn is_farbfeld(file: &[u8]) -> bool {
    file.starts_with(b"farbfeld")
}

/// Everything about an image except its pixels.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Info {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
}

decoder! {
    /// Decodes a farbfeld file held in memory.
}

impl Decoder<'_> {
    /// Reads everything but the pixels.
    pub fn read_info(&self) -> Result<Info, DecodeError> {
        if !is_farbfeld(self.file) {
            return Err(DecodeError::UnknownFormat);
        }
        let numbers = self.file.get(8..HEADER).ok_or(DecodeError::Truncated)?.as_chunks().0;
        let [width, height] = [0, 1].map(|i| u32::from_be_bytes(numbers[i]));
        if width == 0 || height == 0 {
            return Err(DecodeError::Invalid("image dimensions"));
        }
        Ok(Info { width, height })
    }

    /// Decodes the image.
    pub fn decode(&self) -> Result<Image, DecodeError> {
        let Info { width, height } = self.read_info()?;
        let count = self.settings.samples(width, height, 4, 2)?;
        let stored = self.file[HEADER..].as_chunks().0;
        let is_short = stored.len() < count;
        let result = if is_short { Err(DecodeError::Truncated) } else { Ok(()) };
        let damaged = self.settings.check(result)?;
        let mut samples = vec![0; count];
        for (to, &from) in samples.iter_mut().zip(stored) {
            *to = u16::from_be_bytes(from);
        }
        let image = Image::new(width, height, Channels::Rgba, Samples::U16(samples));
        Ok(Image { damaged, ..image })
    }
}
