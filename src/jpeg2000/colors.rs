//! Makes an image out of the components.

use super::boxes::{Header, Palette};
use super::codestream::{Component, Size};
use super::pixels;
use super::{Alpha, Color};
use crate::{Channels, DecodeError, Samples};

/// Where a channel comes from: a component, and maybe a column of the palette.
#[derive(Clone, Copy)]
pub struct Source {
    pub component: usize,
    column: Option<usize>,
}

/// What the components mean.
pub struct Meaning<'a> {
    pub color: Color,
    pub alpha: Alpha,
    /// The colors, and alpha if there is any.
    pub sources: Vec<Source>,
    palette: Option<&'a Palette>,
}

impl<'a> Meaning<'a> {
    pub fn new(header: &'a Header, size: &Size) -> Result<Self, DecodeError> {
        let components = &size.components;
        let mut channels: Vec<Source> =
            (0..components.len()).map(|component| Source { component, column: None }).collect();
        if let Some(palette) = &header.palette {
            let columns = palette.bits.len();
            channels = header
                .mapping
                .iter()
                .map(|&(component, column)| Source { component, column })
                .collect();
            let is_valid = |s: &Source| {
                s.component < components.len() && s.column.is_none_or(|column| column < columns)
            };
            if channels.is_empty() || !channels.iter().all(is_valid) {
                return Err(DecodeError::Invalid("palette"));
            }
        }

        let count = channels.len();
        let color = match (header.color_space, header.icc_profile.and_then(|icc| icc.get(16..20))) {
            (Some(12), _) | (_, Some(b"CMYK")) if count >= 4 => Color::Cmyk,
            (Some(18), _) if count >= 3 => Color::YCbCr,
            (Some(0 | 15 | 17), _) | (_, Some(b"GRAY")) => Color::Gray,
            (Some(16), _) | (_, Some(b"RGB ")) if count >= 3 => Color::Rgb,
            (Some(space @ (1 | 3 | 4 | 9 | 11 | 13 | 14 | 19..)), _) if count >= 3 => {
                Color::Other(space)
            }
            // The file says nothing, or something impossible.
            _ if count < 3 => Color::Gray,
            // Only the differences of color are stored smaller.
            _ if (components.len() == 3 && header.palette.is_none())
                && (components[0].dx, components[0].dy) != (components[1].dx, components[1].dy)
                && (components[1].dx, components[1].dy) == (components[2].dx, components[2].dy) =>
            {
                Color::YCbCr
            }
            _ => Color::Rgb,
        };
        let colors = match color {
            Color::Gray => 1,
            Color::Cmyk => 4,
            _ => 3,
        };

        let mut sources = channels[..colors].to_vec();
        let mut alpha = (Alpha::None, None);
        if header.definitions.is_empty() {
            // Files with one more channel than colors mean alpha, though they do not say so.
            if count == colors + 1 {
                alpha = (Alpha::Straight, Some(channels[colors]));
            }
        }
        for &[channel, kind, color] in &header.definitions {
            let Some(&channel) = channels.get(channel as usize) else { continue };
            match kind {
                0 if (1..=colors).contains(&(color as usize)) => {
                    sources[color as usize - 1] = channel
                }
                1 if alpha.1.is_none() => alpha = (Alpha::Straight, Some(channel)),
                2 if alpha.1.is_none() => alpha = (Alpha::Premultiplied, Some(channel)),
                _ => {}
            }
        }
        sources.extend(alpha.1);
        Ok(Meaning { color, alpha: alpha.0, sources, palette: header.palette.as_ref() })
    }

    /// The number of samples per pixel in the image, and whether they have 16 bits.
    pub fn output(&self, components: &[Component]) -> (Channels, bool) {
        let channels = match (self.color, self.alpha != Alpha::None) {
            (Color::Gray, false) => Channels::Gray,
            (Color::Gray, true) => Channels::GrayAlpha,
            (_, false) => Channels::Rgb,
            (_, true) => Channels::Rgba,
        };
        (channels, self.sources.iter().any(|&source| self.bits(source, components) > 8))
    }

    fn bits(&self, source: Source, components: &[Component]) -> u8 {
        match (source.column, self.palette) {
            (Some(column), Some(palette)) => palette.bits[column],
            _ => components[source.component].bits,
        }
    }

    /// How many points of the grid a pixel covers: as many as a sample of the finest component.
    pub fn pixel(&self, components: &[Component]) -> (u32, u32) {
        let used = || self.sources.iter().map(|source| &components[source.component]);
        (used().map(|c| c.dx).min().unwrap_or(1), used().map(|c| c.dy).min().unwrap_or(1))
    }

    /// Makes the pixels.
    pub fn convert(&self, size: &Size, planes: &[Option<pixels::Samples>]) -> Samples {
        if self.output(&size.components).1 {
            Samples::U16(self.convert_to(size, planes))
        } else {
            Samples::U8(self.convert_to(size, planes))
        }
    }

    fn convert_to<T: Sample>(&self, size: &Size, planes: &[Option<pixels::Samples>]) -> Vec<T> {
        let (dx, dy) = self.pixel(&size.components);
        let area = Component { bits: 8, dx, dy }.area(size.area);
        let (width, height) = (area.width(), area.height());
        let count = self.output(&size.components).0.count();
        let mut out = vec![T::default(); width * height * count];
        // CMYK has one more sample than the image.
        let mut row = vec![T::default(); width * self.sources.len()];
        let step = self.sources.len();
        for (y, out) in out.chunks_exact_mut(width * count).enumerate() {
            for (i, &source) in self.sources.iter().enumerate() {
                let Some(plane) = &planes[source.component] else { continue };
                let component = plane.component;
                let max_in = (1u64 << self.bits(source, &size.components)) - 1;
                let max = T::MAX as u64;
                let scale = |value: u32| {
                    if max_in == max {
                        T::new(value)
                    } else {
                        T::new(((value as u64 * max + max_in / 2) / max_in) as u32)
                    }
                };
                let look_up = |value: u32| match (source.column, self.palette) {
                    (Some(column), Some(palette)) => {
                        let columns = palette.bits.len();
                        let last = palette.colors.len() / columns - 1;
                        palette.colors[(value as usize).min(last) * columns + column]
                    }
                    _ => value,
                };
                // The sample of a smaller component that covers the pixel.
                let find =
                    |i: usize, first: u32, step: u32, own: u32, own_first: u32, len: usize| {
                        let at = (first as u64 + i as u64) * step as u64 / own as u64;
                        (at.saturating_sub(own_first as u64) as usize).min(len - 1)
                    };
                let own = plane.area;
                let line = find(y, area.y0, dy, component.dy, own.y0, own.height());
                let line = &plane.values[line * own.width()..][..own.width()];
                let to = row[i..].iter_mut().step_by(step);
                if component.dx == dx {
                    to.zip(line).for_each(|(to, &value)| *to = scale(look_up(value)));
                } else {
                    for (x, to) in to.enumerate() {
                        let x = find(x, area.x0, dx, component.dx, own.x0, own.width());
                        *to = scale(look_up(line[x]));
                    }
                }
            }
            for (out, pixel) in out.chunks_exact_mut(count).zip(row.chunks_exact_mut(step)) {
                if self.alpha == Alpha::Premultiplied {
                    let (alpha, colors) = pixel.split_last_mut().expect("pixels have samples");
                    colors.iter_mut().for_each(|color| *color = color.over(*alpha));
                }
                match self.color {
                    Color::Cmyk => {
                        let light = T::MAX - pixel[3].into();
                        for (out, ink) in out.iter_mut().zip(&pixel[..3]) {
                            let value = (T::MAX - (*ink).into()) as u64 * light as u64;
                            *out = T::new(((value + T::MAX as u64 / 2) / T::MAX as u64) as u32);
                        }
                        if let [_, _, _, alpha] = out {
                            *alpha = pixel[4];
                        }
                    }
                    Color::YCbCr => {
                        let middle = (T::MAX / 2 + 1) as f32;
                        let [y, blue, red] = [0, 1, 2].map(|i| pixel[i].into() as f32);
                        let (blue, red) = (blue - middle, red - middle);
                        let rgb = [
                            y + 1.402 * red,
                            y - 0.344_136 * blue - 0.714_136 * red,
                            y + 1.772 * blue,
                        ];
                        for (out, value) in out.iter_mut().zip(rgb) {
                            *out = T::new(((value + 0.5).max(0.0) as u32).min(T::MAX));
                        }
                        if let [_, _, _, alpha] = out {
                            *alpha = pixel[3];
                        }
                    }
                    _ => out.copy_from_slice(pixel),
                }
            }
        }
        out
    }
}

trait Sample: Copy + Default + Into<u32> {
    const MAX: u32;
    fn new(value: u32) -> Self;

    /// Reverts the multiplication with alpha.
    fn over(self, alpha: Self) -> Self {
        let (value, alpha): (u32, u32) = (self.into(), alpha.into());
        let straight =
            (value as u64 * Self::MAX as u64 + alpha as u64 / 2).checked_div(alpha as u64);
        Self::new(straight.unwrap_or(0).min(Self::MAX as u64) as u32)
    }
}

impl Sample for u8 {
    const MAX: u32 = 255;
    fn new(value: u32) -> Self {
        value as u8
    }
}

impl Sample for u16 {
    const MAX: u32 = 65535;
    fn new(value: u32) -> Self {
        value as u16
    }
}
