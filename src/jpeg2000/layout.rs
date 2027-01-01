//! How a component of a tile is divided: into resolutions, their bands, precincts and
//! code-blocks.

use super::block::{Kind, Style};
use super::codestream::{Coding, Component, Quantization};
use super::packet::Tree;
use super::wavelet::Area;
use crate::DecodeError;

/// A component of a tile.
pub struct Plane {
    pub component: Component,
    pub area: Area,
    /// From the smallest to the largest.
    pub resolutions: Vec<Resolution>,
}

pub struct Resolution {
    pub area: Area,
    /// How often the image was halved to get here.
    halvings: u32,
    /// The size of the precincts, as powers of two.
    precinct: (u32, u32),
    /// How many precincts are side by side.
    columns: usize,
    pub bands: Vec<Band>,
    pub precincts: Vec<Precinct>,
}

pub struct Band {
    pub kind: Kind,
    pub area: Area,
    /// Where the band starts among the coefficients of the plane.
    pub start: (usize, usize),
    /// The number of planes of bits.
    pub planes: u32,
    /// The size of the steps that the coefficients are stored in.
    pub step: f32,
}

/// The code-blocks for one region of the image, in one resolution.
pub struct Precinct {
    /// How many layers were read.
    pub layers: u32,
    /// Its part of each band, and the size of the code-blocks as powers of two.
    areas: Vec<Area>,
    block: (u32, u32),
    style: Style,
    /// Empty until there is data.
    pub bands: Vec<PrecinctBand>,
}

pub struct PrecinctBand {
    pub columns: usize,
    /// In rows.
    pub blocks: Vec<Block>,
    /// The layer in which each block has data for the first time.
    pub first_layers: Tree,
    pub empty_planes: Tree,
}

pub struct Block {
    pub area: Area,
    pub style: Style,
    /// How many planes from the top have only zeros.
    pub empty_planes: u32,
    pub passes: u32,
    pub length_bits: u32,
    pub segments: Vec<Segment>,
}

/// Passes that share their data.
pub struct Segment {
    pub passes: u32,
    pub capacity: u32,
    /// Where the data is in the tile.
    pub data: Vec<(usize, usize)>,
}

impl Style {
    /// How many passes a segment can have that starts after so many others.
    ///
    /// `more` is how many there are now.
    pub fn capacity(self, passes: u32, more: u32) -> u32 {
        match passes {
            // The first pass of three, after empty groups of three. Then the two others.
            _ if self.is_fast() && passes.is_multiple_of(3) => (more - 1) / 3 * 3 + 1,
            _ if self.is_fast() => 3 - passes % 3,
            _ if self.has_separate_passes() => 1,
            _ if !self.has_plain_passes() => u32::MAX,
            0 => 10,
            // Two with plain bits, and one without.
            _ if passes % 3 == 1 => 2,
            _ => 1,
        }
    }
}

impl Plane {
    /// `tile` is the area of the tile on the grid. The tile can have at most `room` more
    /// precincts, which are counted down.
    pub fn new(
        component: Component,
        tile: Area,
        (coding, quantization, shift): (&Coding, &Quantization, u32),
        room: &mut usize,
    ) -> Result<Plane, DecodeError> {
        let area = component.area(tile);
        let levels = coding.levels;
        let mut resolutions: Vec<Resolution> = Vec::with_capacity(levels + 1);
        for (i, &precinct) in coding.precincts.iter().enumerate() {
            let halvings = (levels - i) as u32;
            let smaller = resolutions.last().map(|r| r.area);
            let kinds = match smaller {
                None => &[Kind::LowLow][..],
                Some(_) => &[Kind::HighLow, Kind::LowHigh, Kind::HighHigh],
            };
            let mut bands = Vec::with_capacity(kinds.len());
            for (j, &kind) in kinds.iter().enumerate() {
                let index = if i == 0 { 0 } else { 3 * i - 2 + j };
                let (exponent, mantissa) =
                    quantization.step(index, i).ok_or(DecodeError::Invalid("quantization"))?;
                let (is_right, is_lower, gain) = match kind {
                    Kind::LowLow => (false, false, 0),
                    Kind::HighLow => (true, false, 1),
                    Kind::LowHigh => (false, true, 1),
                    Kind::HighHigh => (true, true, 2),
                };
                let smaller = smaller.unwrap_or_default();
                let range = (component.bits as i32 + gain - exponent as i32) as f32;
                bands.push(Band {
                    kind,
                    area: band_area(area, halvings + (i > 0) as u32, is_right, is_lower),
                    start: (
                        if is_right { smaller.width() } else { 0 },
                        if is_lower { smaller.height() } else { 0 },
                    ),
                    planes: (quantization.guard_bits + exponent + shift).saturating_sub(1),
                    step: range.exp2() * (1.0 + mantissa as f32 / 2048.0),
                });
            }
            let area = band_area(area, halvings, false, false);
            let mut resolution =
                Resolution { area, halvings, precinct, columns: 0, bands, precincts: Vec::new() };
            resolution.divide(coding, i > 0, room)?;
            resolutions.push(resolution);
        }
        Ok(Plane { component, area, resolutions })
    }
}

/// The part of a band that belongs to an area of the image, after `halvings`.
fn band_area(area: Area, halvings: u32, is_right: bool, is_lower: bool) -> Area {
    let scale = |x: u32, is_high: bool| {
        let offset = if is_high { 1u64 << (halvings - 1) } else { 0 };
        (x as u64).saturating_sub(offset).div_ceil(1 << halvings) as u32
    };
    Area {
        x0: scale(area.x0, is_right),
        y0: scale(area.y0, is_lower),
        x1: scale(area.x1, is_right),
        y1: scale(area.y1, is_lower),
    }
}

impl Resolution {
    /// Makes the precincts. The bands of all resolutions but the first have half its size.
    fn divide(
        &mut self,
        coding: &Coding,
        has_half_bands: bool,
        room: &mut usize,
    ) -> Result<(), DecodeError> {
        let area = self.area;
        if area.is_empty() {
            return Ok(());
        }
        let (width, height) = self.precinct;
        let (left, top) = (area.x0 >> width, area.y0 >> height);
        self.columns = (((area.x1 - 1) >> width) - left + 1) as usize;
        let rows = (((area.y1 - 1) >> height) - top + 1) as usize;
        let count = rows.checked_mul(self.columns).ok_or(DecodeError::Truncated)?;
        *room = room.checked_sub(count).ok_or(DecodeError::Truncated)?;
        let half = has_half_bands as u32;
        let (width, height) = (width - half, height - half);
        let block = (coding.block.0.min(width), coding.block.1.min(height));
        self.precincts = (0..count)
            .map(|i| {
                let x = left + (i % self.columns) as u32;
                let y = top + (i / self.columns) as u32;
                let areas = self.bands.iter().map(|band| cell(band.area, (x, y), (width, height)));
                Precinct {
                    layers: 0,
                    areas: areas.collect(),
                    block,
                    style: coding.style,
                    bands: Vec::new(),
                }
            })
            .collect();
        Ok(())
    }

    /// Where a precinct starts on the grid.
    pub fn place(&self, precinct: usize, plane: &Plane, tile: Area) -> (u32, u32) {
        let start = |first: u32, i: usize, size: u32, step: u32, low: u32| {
            let start = ((first >> size) as u128 + i as u128) << size << self.halvings;
            // It is in the tile, except that the first one can start before it.
            (start * step as u128).clamp(low as u128, u32::MAX as u128) as u32
        };
        let (x, y) = (precinct % self.columns, precinct / self.columns);
        let Component { dx, dy, .. } = plane.component;
        (
            start(self.area.x0, x, self.precinct.0, dx, tile.x0),
            start(self.area.y0, y, self.precinct.1, dy, tile.y0),
        )
    }
}

/// The part of an area that is in a cell of a grid. `size` is a power of two.
fn cell(area: Area, (x, y): (u32, u32), size: (u32, u32)) -> Area {
    let edge = |i: u32, size: u32, low: u32, high: u32| {
        ((i as u64) << size).clamp(low as u64, high.max(low) as u64) as u32
    };
    Area {
        x0: edge(x, size.0, area.x0, area.x1),
        y0: edge(y, size.1, area.y0, area.y1),
        x1: edge(x + 1, size.0, area.x0, area.x1),
        y1: edge(y + 1, size.1, area.y0, area.y1),
    }
}

impl Precinct {
    /// Makes the code-blocks, if that was not done before.
    pub fn prepare(&mut self) {
        if !self.bands.is_empty() {
            return;
        }
        let (block, style) = (self.block, self.style);
        let make = |&area: &Area| {
            if area.is_empty() {
                return PrecinctBand {
                    columns: 0,
                    blocks: Vec::new(),
                    first_layers: Tree::default(),
                    empty_planes: Tree::default(),
                };
            }
            let (left, top) = (area.x0 >> block.0, area.y0 >> block.1);
            let columns = (((area.x1 - 1) >> block.0) - left + 1) as usize;
            let rows = (((area.y1 - 1) >> block.1) - top + 1) as usize;
            let blocks = (0..rows * columns).map(|i| Block {
                area: cell(area, (left + (i % columns) as u32, top + (i / columns) as u32), block),
                style,
                empty_planes: 0,
                passes: 0,
                length_bits: 3,
                segments: Vec::new(),
            });
            PrecinctBand {
                columns,
                blocks: blocks.collect(),
                first_layers: Tree::new(columns, rows),
                empty_planes: Tree::new(columns, rows),
            }
        };
        self.bands = self.areas.iter().map(make).collect();
    }
}
