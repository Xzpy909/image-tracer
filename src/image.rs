//! The image that all decoders give.

/// A decoded image.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct Image {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// What the samples of a pixel are.
    pub channels: Channels,
    /// The pixels: rows from top to bottom, without padding.
    pub samples: Samples,
    /// The ICC profile of the colors, if the file has one. It is not applied.
    pub icc_profile: Option<Vec<u8>>,
    /// Whether a tolerant decoder found damage, so that pixels may be wrong or
    /// missing. Missing ones are zero.
    pub damaged: bool,
}

/// The samples of a pixel, in this order. Alpha is not premultiplied.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[allow(missing_docs)]
pub enum Channels {
    Gray,
    GrayAlpha,
    Rgb,
    Rgba,
}

impl Channels {
    /// The number of samples in a pixel.
    pub const fn count(self) -> usize {
        match self {
            Channels::Gray => 1,
            Channels::GrayAlpha => 2,
            Channels::Rgb => 3,
            Channels::Rgba => 4,
        }
    }

    /// Whether there is an alpha channel.
    pub const fn has_alpha(self) -> bool {
        matches!(self, Channels::GrayAlpha | Channels::Rgba)
    }
}

/// The samples of an image. They use the whole range of their type, whatever the
/// range in the file is.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum Samples {
    /// From 0 to 255.
    U8(Vec<u8>),
    /// From 0 to 65535, for files with more than 8 bits.
    U16(Vec<u16>),
    /// As stored. 1 is usually white, but samples can be larger, or negative.
    F32(Vec<f32>),
}

impl Image {
    pub(crate) fn new(width: u32, height: u32, channels: Channels, samples: Samples) -> Self {
        Image { width, height, channels, samples, icc_profile: None, damaged: false }
    }

    /// The pixels with 8 bits per sample, whatever they are stored as: red, green,
    /// blue and alpha.
    ///
    /// Floating point samples are cut to the range from 0 to 1. They are not
    /// converted from linear light.
    pub fn to_rgba8(&self) -> Vec<u8> {
        self.convert::<4>()
    }

    /// Like [`to_rgba8`](Self::to_rgba8), but without alpha, which is ignored.
    pub fn to_rgb8(&self) -> Vec<u8> {
        self.convert::<3>()
    }

    fn convert<const N: usize>(&self) -> Vec<u8> {
        match &self.samples {
            Samples::U8(samples) if self.channels.count() == N => samples.clone(),
            Samples::U8(samples) => arrange::<_, N>(samples, self.channels, |s| s),
            Samples::U16(samples) => arrange::<_, N>(samples, self.channels, |s| {
                // Rounded to nearest.
                ((s as u32 * 255 + 32767) / 65535) as u8
            }),
            Samples::F32(samples) => arrange::<_, N>(samples, self.channels, |s| {
                // Numbers out of range are cut, and NaN becomes 0.
                (s * 255.0 + 0.5) as u8
            }),
        }
    }
}

/// Makes pixels of `N` = 3 or 4 channels.
fn arrange<T: Copy, const N: usize>(
    samples: &[T],
    channels: Channels,
    to_8_bits: impl Fn(T) -> u8,
) -> Vec<u8> {
    let count = channels.count();
    let mut out = vec![255; samples.len() / count * N];
    for (to, from) in out.as_chunks_mut::<N>().0.iter_mut().zip(samples.chunks_exact(count)) {
        let rgba = match *from {
            [v] => [v, v, v].map(&to_8_bits).into_iter().chain(None),
            [v, a] => [v, v, v].map(&to_8_bits).into_iter().chain(Some(to_8_bits(a))),
            [r, g, b] => [r, g, b].map(&to_8_bits).into_iter().chain(None),
            [r, g, b, a, ..] => [r, g, b].map(&to_8_bits).into_iter().chain(Some(to_8_bits(a))),
            [] => continue,
        };
        to.iter_mut().zip(rgba).for_each(|(to, sample)| *to = sample);
    }
    out
}
