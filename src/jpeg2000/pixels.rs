//! Decodes the samples of all tiles.

use super::block::BlockDecoder;
use super::codestream::{Codestream, Component, Tile};
use super::layout::{Block, Plane};
use super::packet;
use super::wavelet::{synthesize, Area, Coefficient};
use crate::{DecodeError, Settings};

/// The samples of a component. Signed ones are moved up, so that the smallest is zero.
pub struct Samples {
    pub component: Component,
    pub area: Area,
    pub values: Vec<u32>,
}

impl Samples {
    /// A row of pixels. Each of them covers `dx` times `dy` points of the grid, and `area` has
    /// all. Pixels get the sample that covers them if the component is smaller.
    pub fn row(
        &self,
        y: usize,
        area: Area,
        (dx, dy): (u32, u32),
    ) -> impl Iterator<Item = u32> + '_ {
        let find = |i: usize, first: u32, step: u32, own: u32, own_first: u32, len: usize| {
            let at = (first as u64 + i as u64) * step as u64 / own as u64;
            (at.saturating_sub(own_first as u64) as usize).min(len - 1)
        };
        let (own, component) = (self.area, self.component);
        let line = find(y, area.y0, dy, component.dy, own.y0, own.height());
        let line = &self.values[line * own.width()..][..own.width()];
        (0..area.width()).map(move |x| match component.dx == dx {
            true => line[x],
            false => line[find(x, area.x0, dx, component.dx, own.x0, own.width())],
        })
    }
}

/// A component of a tile after the wavelet.
enum Coefficients {
    Whole(Vec<i32>),
    Large(Vec<i64>),
    Float(Vec<f32>),
}

/// Decodes the components that are used, and tells whether there was damage.
pub fn decode(
    stream: &Codestream,
    is_used: impl Fn(usize) -> bool,
    settings: &Settings,
) -> Result<(Vec<Option<Samples>>, bool), DecodeError> {
    let (tiles, result) = stream.tiles();
    let mut damaged = false;
    let mut check = |result: Result<(), DecodeError>| match result {
        Err(error) if !settings.tolerant => Err(error),
        result => {
            damaged |= result.is_err();
            Ok(())
        }
    };
    check(result)?;
    check(if tiles.iter().any(Option::is_none) { Err(DecodeError::Truncated) } else { Ok(()) })?;

    let size = &stream.size;
    let mut all: Vec<Option<Samples>> = Vec::with_capacity(size.components.len());
    for (i, &component) in size.components.iter().enumerate() {
        let area = component.area(size.area);
        // Those that are not used need memory too.
        settings.samples(area.x1 - area.x0, area.y1 - area.y0, 1, 1)?;
        let is_used = is_used(i) && !area.is_empty();
        all.push(is_used.then(|| {
            let values = vec![0; area.width() * area.height()];
            Samples { component, area, values }
        }));
    }
    let mut blocks = BlockDecoder::default();
    for (index, tile) in tiles.iter().enumerate() {
        if let Some(tile) = tile {
            check(decode_tile(tile, size.tile(index), &mut all, &size.components, &mut blocks))?;
        }
    }
    Ok((all, damaged))
}

/// Decodes a tile. If its data is damaged, this uses what comes before that.
fn decode_tile(
    tile: &Tile,
    area: Area,
    all: &mut [Option<Samples>],
    components: &[Component],
    blocks: &mut BlockDecoder,
) -> Result<(), DecodeError> {
    let parameters = &tile.parameters;
    let joined;
    let data = match tile.parts[..] {
        [data] => data,
        _ => {
            joined = tile.parts.concat();
            &joined[..]
        }
    };
    // Every packet has at least one byte. This guards against endless empty ones.
    let mut room = data.len() + tile.headers.as_ref().map_or(0, Vec::len);
    let mut planes = Vec::with_capacity(components.len());
    for (i, &component) in components.iter().enumerate() {
        planes.push(Plane::new(component, area, parameters.component(i)?, &mut room)?);
    }
    let mut result = packet::read(parameters, area, &mut planes, data, tile.headers.as_deref());

    let mixes_colors = parameters.mixes_colors
        && planes.len() >= 3
        && planes[1].area == planes[0].area
        && planes[2].area == planes[0].area;
    let is_mixed = |i: usize| mixes_colors && i < 3;
    let needs_colors = all.iter().take(3).any(Option::is_some);
    // The wavelet and mixed colors need a few more bits than the samples have.
    let is_large = components.iter().any(|component| component.bits > 26);
    let mut decoded = Vec::with_capacity(planes.len());
    for (i, plane) in planes.iter().enumerate() {
        let is_needed = all[i].is_some() || is_mixed(i) && needs_colors;
        let (coding, _, shift) = parameters.component(i)?;
        let result = &mut result;
        decoded.push(match (is_needed, coding.reversible) {
            (false, _) => None,
            (true, true) if is_large => {
                Some(Coefficients::Large(read_plane(plane, data, shift, blocks, result)?))
            }
            (true, true) => {
                Some(Coefficients::Whole(read_plane(plane, data, shift, blocks, result)?))
            }
            (true, false) => {
                Some(Coefficients::Float(read_plane(plane, data, shift, blocks, result)?))
            }
        });
    }
    if mixes_colors && needs_colors {
        match &mut decoded[..3] {
            [Some(Coefficients::Whole(a)), Some(Coefficients::Whole(b)), Some(Coefficients::Whole(c))] => {
                for ((a, b), c) in a.iter_mut().zip(b).zip(c) {
                    let green = a.wrapping_sub(b.wrapping_add(*c) >> 2);
                    (*a, *b, *c) = (c.wrapping_add(green), green, b.wrapping_add(green));
                }
            }
            [Some(Coefficients::Large(a)), Some(Coefficients::Large(b)), Some(Coefficients::Large(c))] => {
                for ((a, b), c) in a.iter_mut().zip(b).zip(c) {
                    let green = a.wrapping_sub(b.wrapping_add(*c) >> 2);
                    (*a, *b, *c) = (c.wrapping_add(green), green, b.wrapping_add(green));
                }
            }
            [Some(Coefficients::Float(a)), Some(Coefficients::Float(b)), Some(Coefficients::Float(c))] => {
                for ((a, b), c) in a.iter_mut().zip(b).zip(c) {
                    let (y, blue, red) = (*a, *b, *c);
                    *a = y + 1.402 * red;
                    *b = y - 0.344_136 * blue - 0.714_136 * red;
                    *c = y + 1.772 * blue;
                }
            }
            _ => return Err(DecodeError::Invalid("colors with different wavelets")),
        }
    }

    for (i, ((samples, plane), decoded)) in all.iter_mut().zip(&planes).zip(decoded).enumerate() {
        let (Some(samples), Some(decoded)) = (samples, decoded) else { continue };
        let middle = 1i64 << (samples.component.bits - 1);
        let max = 2 * middle - 1;
        if let Some(curve) = &parameters.components[i].curve {
            let is_signed = samples.component.is_signed;
            let apply = |value: f64| {
                let value = curve.apply(value, middle as f64, is_signed);
                (value as i64).saturating_add(middle).clamp(0, max) as u32
            };
            match decoded {
                Coefficients::Whole(values) => {
                    store(samples, plane.area, &values, |value| apply(value as f64))
                }
                Coefficients::Large(values) => {
                    store(samples, plane.area, &values, |value| apply(value as f64))
                }
                Coefficients::Float(values) => {
                    store(samples, plane.area, &values, |value| apply(value as f64))
                }
            }
            continue;
        }
        match decoded {
            Coefficients::Whole(values) => store(samples, plane.area, &values, |value| {
                (value as i64 + middle).clamp(0, max) as u32
            }),
            Coefficients::Large(values) => store(samples, plane.area, &values, |value| {
                value.saturating_add(middle).clamp(0, max) as u32
            }),
            Coefficients::Float(values) => store(samples, plane.area, &values, |value| {
                // As numbers with 64 bits, because 32 are not exact enough for all samples.
                (value as f64 + middle as f64).round_ties_even().clamp(0.0, max as f64) as u32
            }),
        }
    }
    result
}

/// Copies the samples of a tile to their place in the image.
fn store<T: Copy>(to: &mut Samples, area: Area, values: &[T], convert: impl Fn(T) -> u32) {
    if area.is_empty() {
        return;
    }
    let stride = to.area.width();
    let (x, y) = ((area.x0 - to.area.x0) as usize, (area.y0 - to.area.y0) as usize);
    let rows = to.values.chunks_exact_mut(stride).skip(y);
    for (to, from) in rows.zip(values.chunks_exact(area.width())) {
        for (to, &from) in to[x..].iter_mut().zip(from) {
            *to = convert(from);
        }
    }
}

/// Decodes the code-blocks of a component and puts its bands together. Damaged ones become zero,
/// and `result` an error.
fn read_plane<T: Coefficient>(
    plane: &Plane,
    data: &[u8],
    shift: u32,
    decoder: &mut BlockDecoder,
    result: &mut Result<(), DecodeError>,
) -> Result<Vec<T>, DecodeError> {
    let stride = plane.area.width();
    let mut out = vec![T::default(); stride * plane.area.height()];
    let mut joined = Vec::new();
    let mut is_empty = true;
    for resolution in &plane.resolutions {
        for precinct in &resolution.precincts {
            for (band, part) in resolution.bands.iter().zip(&precinct.bands) {
                for block in part.blocks.iter().filter(|block| block.passes > 0) {
                    let planes = band.planes.saturating_sub(block.empty_planes);
                    let (count, most) =
                        if block.style.is_fast() { (band.planes, 40) } else { (planes, 31) };
                    if count > most {
                        return Err(DecodeError::Unsupported("so many planes of bits"));
                    }
                    if planes == 0 {
                        continue;
                    }
                    is_empty = false;
                    // One piece of data for each segment, one after the other.
                    joined.clear();
                    let mut ends = Vec::with_capacity(block.segments.len());
                    for segment in &block.segments {
                        for &(start, end) in &segment.data {
                            joined.extend_from_slice(&data[start..end]);
                        }
                        ends.push(joined.len());
                    }
                    let size = (block.area.width(), block.area.height());
                    if block.style.is_fast() {
                        let planes = (planes, block.empty_planes);
                        if let Err(error) =
                            decode_fast(decoder, block, size, planes, &joined, &ends)
                        {
                            decoder.start(size.0, size.1);
                            *result = Err(error);
                        }
                    } else {
                        let segments = block.segments.iter().enumerate().map(|(i, segment)| {
                            let start = if i == 0 { 0 } else { ends[i - 1] };
                            (segment.passes, &joined[start..ends[i]])
                        });
                        decoder.decode(size, band.kind, block.style, planes, segments);
                    }

                    let x = band.start.0 + (block.area.x0 - band.area.x0) as usize;
                    let y = band.start.1 + (block.area.y0 - band.area.y0) as usize;
                    for (to, from) in out[y * stride..].chunks_mut(stride).zip(decoder.rows()) {
                        for (to, (mut value, negative)) in to[x..].iter_mut().zip(from) {
                            // Important coefficients were moved above all others.
                            if shift > 0 && value >> (shift + 1).min(63) != 0 {
                                value >>= shift;
                            }
                            *to = T::new(value, negative, band.step);
                        }
                    }
                }
            }
        }
    }
    if !is_empty {
        let areas: Vec<Area> = plane.resolutions.iter().map(|r| r.area).collect();
        synthesize(&mut out, stride, &areas);
    }
    Ok(out)
}

/// Decodes a block of High-Throughput JPEG 2000. `data` has all segments, which end at `ends`.
fn decode_fast(
    decoder: &mut BlockDecoder,
    block: &Block,
    size: (usize, usize),
    (planes, empty): (u32, u32),
    data: &[u8],
    ends: &[usize],
) -> Result<(), DecodeError> {
    // Each group of three passes starts again one plane lower. The last one with data counts.
    let mut before = 0;
    let mut last = None;
    for (i, segment) in block.segments.iter().enumerate() {
        let start = if i == 0 { 0 } else { ends[i - 1] };
        if before % 3 == 0 && ends[i] > start {
            last = Some((i, start, (before + segment.passes - 1) / 3));
        }
        before += segment.passes;
    }
    let Some((i, start, groups)) = last else {
        decoder.start(size.0, size.1);
        return Ok(());
    };
    let planes = planes.checked_sub(groups).filter(|&planes| planes > 0);
    let planes = planes.ok_or(DecodeError::Invalid("number of passes"))?;
    let first = &data[start..ends[i]];
    let (passes, others) = match block.segments.get(i + 1) {
        Some(segment) => (1 + segment.passes, &data[ends[i]..ends[i + 1]]),
        None => (1, &[][..]),
    };
    let has_separate_stripes = block.style.has_separate_stripes();
    decoder.decode_fast(
        size,
        (planes, empty + groups),
        passes,
        (first, others),
        has_separate_stripes,
    )
}
